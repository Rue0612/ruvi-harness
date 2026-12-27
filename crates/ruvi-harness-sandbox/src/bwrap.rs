//! Top-level `bubblewrap` (`bwrap --unshare-all`) + Landlock launcher for
//! Zero-Trust Zones A and C (Ruvi ADR 0009 & ADR 0015).
//!
//! Neither Zone A (agents/drivers) nor Zone C (offline console commands) ever
//! receives `--share-net`. Protected worktree paths (`.git`, `.claude`, `.ruvi`,
//! `.mcp.json`, `.envrc`) are mounted read-only on top of the writable
//! worktree, including empty read-only overlays over absent paths (preventing
//! CVE-2026-25725).

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::bubblewrap::Bubblewrap;
use crate::bwrap_args::{LaunchInputs, build_bwrap_args};
#[cfg(target_os = "linux")]
use crate::bwrap_exec::{create_empty_guard_dir, wait_with_timeout};
use crate::path_guard::PathEscapeError;
use crate::run_stop::RunStop;

pub use crate::bwrap_exec::MAX_ZONE_C_OUTPUT_BYTES;
pub use crate::bwrap_specs::{StubGuard, ZoneASpec, ZoneCSpec, ZoneGit, is_mount_placeholder};

/// Bubblewrap executable name searched on `$PATH`.
pub const BUBBLEWRAP_PROGRAM: &str = "bwrap";
/// Default wall-clock timeout for Zone C console commands.
pub const DEFAULT_CONSOLE_TIMEOUT: Duration = Duration::from_secs(120);
/// Worktree directories mounted read-only (with an empty overlay if absent).
pub const PROTECTED_WORKTREE_DIRS: &[&str] = &[".claude", ".ruvi", ".cargo"];
/// Worktree files mounted read-only (overlaid with `/dev/null` if absent).
pub const PROTECTED_WORKTREE_FILES: &[&str] = &[
    ".mcp.json",
    WORKTREE_DOT_ENVRC,
    ".gitattributes",
    ".gitmodules",
];
/// Worktree `.git` entry protected read-only inside the sandbox.
pub(crate) const WORKTREE_DOT_GIT: &str = ".git";
/// Worktree `.env` file overlaid with canary values in Zones A and C.
pub(crate) const WORKTREE_DOT_ENV: &str = ".env";
/// Worktree direnv script, which shows nothing in Zones A and C.
pub(crate) const WORKTREE_DOT_ENVRC: &str = ".envrc";

/// Why a top-level `bwrap + Landlock` sandbox launch failed.
#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    /// `bwrap` was not found on `$PATH` (fail-closed: never run unconfined).
    #[error("bubblewrap (`{BUBBLEWRAP_PROGRAM}`) is not installed on PATH")]
    BubblewrapMissing,
    /// Platform does not support Linux `bwrap + Landlock` namespaces.
    #[error("top-level bwrap + Landlock sandbox is only supported on Linux")]
    UnsupportedPlatform,
    /// A path violated worktree confinement or used a symlink escape.
    #[error(transparent)]
    PathEscape(#[from] PathEscapeError),
    /// Host filesystem or process spawning failure.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Command shims need the agent's MCP socket to reach the daemon.
    #[error("command shims need the agent's MCP socket")]
    ShimWithoutMcp,
    /// Command shims cannot hide the real toolchains in a mounted home.
    #[error("command shims cannot run with the toolchain home mounted")]
    ShimWithToolchainHome,
    /// A shimmed program sits where the agent can write, so no mount hides it.
    #[error("cannot cover `{program}` at {}: the agent can write there", path.display())]
    ShimUncoverable {
        /// The shimmed program name.
        program: String,
        /// Where it was found.
        path: PathBuf,
    },
}

/// Output and exit status of a Zone C sandboxed command run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunOutcome {
    /// Process exit code, or `None` if killed by signal or timeout.
    pub exit_code: Option<i32>,
    /// Captured standard output bytes (capped at [`MAX_ZONE_C_OUTPUT_BYTES`]).
    pub stdout: Vec<u8>,
    /// Captured standard error bytes (capped at [`MAX_ZONE_C_OUTPUT_BYTES`]).
    pub stderr: Vec<u8>,
    /// `true` when the command exceeded its wall-clock timeout and its
    /// process tree was terminated.
    pub timed_out: bool,
}

/// Launches Zone A and Zone C commands inside top-level `bwrap --unshare-all`
/// wrapped around the Landlock trampoline (`<trampoline> sandbox-exec ...`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneLauncher {
    /// Executable providing `sandbox-exec` (`ruvi-harnessd` or `ruvi-harness`).
    pub trampoline: PathBuf,
    /// The host's `bwrap`, if available on `$PATH`.
    pub bubblewrap: Option<Bubblewrap>,
}

impl ZoneLauncher {
    /// Creates a launcher resolving `bwrap` from `path_var`.
    #[must_use]
    pub fn new(trampoline: PathBuf, path_var: Option<&OsStr>) -> Self {
        Self {
            trampoline,
            bubblewrap: Bubblewrap::find(path_var),
        }
    }

    /// Builds `bwrap` argv for a Zone A agent/driver command (without `--share-net`).
    pub fn build_zone_a_args(
        &self,
        spec: &ZoneASpec<'_>,
        empty_ro_dir: &Path,
        program: &OsStr,
        args: &[OsString],
    ) -> Result<(Vec<OsString>, StubGuard), SandboxError> {
        let mut policy = spec.policy();
        let shims = crate::shim_mounts::shim_mounts(spec, &policy.write)?;
        let mut read_only: Vec<(&Path, &Path)> = spec.read_only_files.to_vec();
        read_only.extend(
            shims
                .iter()
                .map(|dest| (self.trampoline.as_path(), dest.as_path())),
        );
        read_only.extend(spec.hidden_dirs.iter().map(|dir| (empty_ro_dir, *dir)));
        read_only.push((spec.proxy_socket_dir, Path::new(crate::ZONE_A_PROXY_DIR)));
        if let Some(mcp_dir) = spec.mcp_socket_dir {
            read_only.push((mcp_dir, Path::new(crate::ZONE_A_MCP_DIR)));
            // The agent starts `<trampoline> mcp-bridge` as its MCP server.
            policy.read.push(self.trampoline.clone());
            policy.execute.push(self.trampoline.clone());
        }
        // Mounted writable for the trampoline, which binds the socket before it
        // applies the policy; the policy lets the program write nothing there.
        let mut writable = spec.writable_dirs.to_vec();
        writable.extend(
            spec.callback_dir
                .map(|dir| (dir, Path::new(crate::ZONE_A_CALLBACK_DIR))),
        );
        let inputs = LaunchInputs {
            policy: &policy,
            worktree: spec.worktree,
            git_link: spec.git.link,
            tmp_dir: spec.tmp_dir,
            cargo_target_dir: None,
            canary_env_file: spec.canary_env_file,
            path_var: spec.path_var,
            extra_env: spec.extra_env,
            read_only_files: &read_only,
            writable_dirs: &writable,
            empty_ro_dir,
        };
        build_bwrap_args(&self.trampoline, &inputs, program, args)
    }

    /// Builds `bwrap` argv for a Zone C offline console command.
    pub fn build_zone_c_args(
        &self,
        spec: &ZoneCSpec<'_>,
        empty_ro_dir: &Path,
        program: &OsStr,
        args: &[OsString],
    ) -> Result<(Vec<OsString>, StubGuard), SandboxError> {
        let policy = spec.policy();
        let inputs = LaunchInputs {
            policy: &policy,
            worktree: spec.worktree,
            git_link: spec.git.link,
            tmp_dir: spec.tmp_dir,
            cargo_target_dir: spec.cargo_target_dir,
            canary_env_file: spec.canary_env_file,
            path_var: spec.path_var,
            extra_env: spec.extra_env,
            read_only_files: &[],
            writable_dirs: &[],
            empty_ro_dir,
        };
        build_bwrap_args(&self.trampoline, &inputs, program, args)
    }

    /// Runs a command in Zone C under top-level `bwrap --unshare-all` + Landlock
    /// with wall-clock timeout and full process-tree kill on expiry.
    #[cfg(target_os = "linux")]
    pub fn run_zone_c(
        &self,
        spec: &ZoneCSpec<'_>,
        program: &OsStr,
        args: &[OsString],
    ) -> Result<RunOutcome, SandboxError> {
        self.run_zone_c_until(spec, program, args, None, &RunStop::default())
    }

    /// Like [`Self::run_zone_c`], ended early by `stop`, and with `input` as
    /// the program's standard input when given, for a program that writes a
    /// file: the write stays confined to Zone C's writable paths, whatever
    /// links the path goes through.
    #[cfg(target_os = "linux")]
    pub fn run_zone_c_until(
        &self,
        spec: &ZoneCSpec<'_>,
        program: &OsStr,
        args: &[OsString],
        input: Option<&[u8]>,
        stop: &RunStop,
    ) -> Result<RunOutcome, SandboxError> {
        let bubblewrap = self
            .bubblewrap
            .as_ref()
            .ok_or(SandboxError::BubblewrapMissing)?;
        let empty_ro_dir = create_empty_guard_dir(spec.tmp_dir)?;
        let policy = spec.policy();
        let inputs = LaunchInputs {
            policy: &policy,
            worktree: spec.worktree,
            git_link: spec.git.link,
            tmp_dir: spec.tmp_dir,
            cargo_target_dir: spec.cargo_target_dir,
            canary_env_file: spec.canary_env_file,
            path_var: spec.path_var,
            extra_env: spec.extra_env,
            read_only_files: &[],
            writable_dirs: &[],
            empty_ro_dir: &empty_ro_dir,
        };
        let (bwrap_args, mut guard) =
            match build_bwrap_args(&self.trampoline, &inputs, program, args) {
                Ok(pair) => pair,
                Err(err) => {
                    let _ = std::fs::remove_dir(&empty_ro_dir);
                    return Err(err);
                }
            };
        guard.own_empty_ro_dir(empty_ro_dir);

        let mut command = bubblewrap.command();
        let stdin = if input.is_some() {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        };
        command
            .args(&bwrap_args)
            .stdin(stdin)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let outcome = wait_with_timeout(command, spec.timeout, input.map(<[u8]>::to_vec), stop)?;
        drop(guard);
        Ok(outcome)
    }

    /// Fail-closed on non-Linux hosts until platform parity exists (ADR 0006).
    #[cfg(not(target_os = "linux"))]
    pub fn run_zone_c_until(
        &self,
        _spec: &ZoneCSpec<'_>,
        _program: &OsStr,
        _args: &[OsString],
        _input: Option<&[u8]>,
        _stop: &RunStop,
    ) -> Result<RunOutcome, SandboxError> {
        Err(SandboxError::UnsupportedPlatform)
    }

    /// Fail-closed on non-Linux hosts until platform parity exists (ADR 0006).
    #[cfg(not(target_os = "linux"))]
    pub fn run_zone_c(
        &self,
        _spec: &ZoneCSpec<'_>,
        _program: &OsStr,
        _args: &[OsString],
    ) -> Result<RunOutcome, SandboxError> {
        Err(SandboxError::UnsupportedPlatform)
    }
}

#[cfg(test)]
#[path = "bwrap_tests.rs"]
mod tests;
