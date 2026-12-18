//! Runs `shell_cargo` commands for real: offline in Zone C (`bwrap
//! --unshare-all` + Landlock), one global console lease per command, a fresh
//! private `TMPDIR` each time and the agent's own `CARGO_TARGET_DIR`.

use std::ffi::{OsStr, OsString};
use std::fmt::Debug;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ruvi_harness_sandbox::{DEFAULT_CONSOLE_TIMEOUT, ResourceLimits, ZoneCSpec, ZoneLauncher};

use crate::agent_shell_cargo::{CargoConsole, CargoRun};

/// The program Zone C runs, resolved from the daemon's `PATH`.
const CARGO_PROGRAM: &str = "cargo";
/// Environment variable naming the home that holds `.cargo` and `.rustup`.
const HOME_ENV: &str = "HOME";
/// Keeps ANSI colour codes out of the text the agent reads.
const CARGO_COLOR_ENV: (&str, &str) = ("CARGO_TERM_COLOR", "never");
/// Prefix of each command's private temporary directory.
const COMMAND_DIR_PREFIX: &str = "cmd-";

/// Takes and returns the global Zone C console leases (quota).
pub trait CommandLeases: Send + Sync + Debug {
    /// Takes one console lease for `task_id`.
    ///
    /// # Errors
    /// When the global console quota is exhausted.
    fn acquire(&self, task_id: &str) -> Result<u64, String>;
    /// Returns a lease taken with [`CommandLeases::acquire`].
    fn release(&self, lease_id: u64);
}

/// Where and how one agent's cargo commands run.
#[derive(Debug)]
pub struct ZoneCCargo {
    /// Builds and runs the sandbox.
    pub launcher: ZoneLauncher,
    /// Console quota.
    pub leases: Arc<dyn CommandLeases>,
    /// The agent's task id, which holds the leases.
    pub task_id: String,
    /// The agent's worktree, where cargo runs.
    pub worktree: PathBuf,
    /// Shared `.git` directory, mounted read-only.
    pub git_common_dir: PathBuf,
    /// Parent of the per-command temporary directories.
    pub console_dir: PathBuf,
    /// The agent's own `CARGO_TARGET_DIR`, kept between commands.
    pub target_dir: PathBuf,
    /// Home whose `.cargo` and `.rustup` cargo may read.
    pub home: Option<PathBuf>,
    /// The daemon's `PATH`.
    pub path_var: Option<OsString>,
    /// Numbers the temporary directories.
    pub seq: AtomicU64,
}

/// Returns its console lease when dropped, whatever happens to the run.
struct LeaseGuard<'a> {
    leases: &'a dyn CommandLeases,
    lease_id: u64,
}

impl Drop for LeaseGuard<'_> {
    fn drop(&mut self) {
        self.leases.release(self.lease_id);
    }
}

impl CargoConsole for ZoneCCargo {
    fn run(&self, args: &[String]) -> Result<CargoRun, String> {
        let lease_id = self.leases.acquire(&self.task_id)?;
        let _lease = LeaseGuard {
            leases: self.leases.as_ref(),
            lease_id,
        };
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let tmp_dir = self.console_dir.join(format!("{COMMAND_DIR_PREFIX}{seq}"));
        let prepared =
            fs::create_dir_all(&tmp_dir).and_then(|()| fs::create_dir_all(&self.target_dir));
        prepared.map_err(|err| format!("cargo could not start: {err}"))?;
        let home = self
            .home
            .as_ref()
            .map(|home| home.to_string_lossy().into_owned());
        let mut env = vec![CARGO_COLOR_ENV];
        if let Some(home) = &home {
            env.push((HOME_ENV, home.as_str()));
        }
        let spec = ZoneCSpec {
            worktree: &self.worktree,
            git_common_dir: &self.git_common_dir,
            tmp_dir: &tmp_dir,
            cargo_target_dir: Some(&self.target_dir),
            canary_env_file: None,
            path_var: self.path_var.as_deref(),
            home: self.home.as_deref(),
            limits: ResourceLimits::console_defaults(),
            timeout: DEFAULT_CONSOLE_TIMEOUT,
            extra_env: &env,
        };
        let os_args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let outcome = self
            .launcher
            .run_zone_c(&spec, OsStr::new(CARGO_PROGRAM), &os_args);
        let _ = fs::remove_dir_all(&tmp_dir);
        let outcome = outcome.map_err(|err| format!("cargo could not start: {err}"))?;
        Ok(CargoRun {
            exit_code: outcome.exit_code,
            stdout: String::from_utf8_lossy(&outcome.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&outcome.stderr).into_owned(),
            timed_out: outcome.timed_out,
        })
    }
}
