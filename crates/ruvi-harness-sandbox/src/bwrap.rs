//! Top-level `bubblewrap` (`bwrap --unshare-all`) + Landlock launcher for
//! Zero-Trust Zones A and C (Ruvi ADR 0009 & ADR 0015).
//!
//! Neither Zone A (agents/drivers) nor Zone C (offline console commands) ever
//! receives `--share-net`. Protected worktree paths (`.git`, `.claude`, `.ruvi`,
//! `.mcp.json`, `.envrc`) are mounted read-only on top of the writable
//! worktree, including empty read-only overlays over absent paths (preventing
//! CVE-2026-25725).

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::bwrap_args::{LaunchInputs, build_bwrap_args};
use crate::egress_proxy::DEFAULT_PROXY_SOCKET_NAME;
use crate::path_guard::PathEscapeError;
use crate::policy::{
    ResourceLimits, SandboxPolicy, append_search_and_toolchain_paths, dedup_policy,
    populate_base_paths,
};

/// Bubblewrap executable name searched on `$PATH`.
pub const BUBBLEWRAP_PROGRAM: &str = "bwrap";
/// Default wall-clock timeout for Zone C console commands.
pub const DEFAULT_CONSOLE_TIMEOUT: Duration = Duration::from_secs(120);
/// Poll interval while waiting for a Zone C child with timeout.
#[cfg(target_os = "linux")]
const TIMEOUT_POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Worktree directories mounted read-only (with an empty overlay if absent).
pub const PROTECTED_WORKTREE_DIRS: &[&str] = &[".claude", ".ruvi"];
/// Worktree files mounted read-only (overlaid with `/dev/null` if absent).
pub const PROTECTED_WORKTREE_FILES: &[&str] = &[".mcp.json", ".envrc"];
/// Worktree `.git` entry protected read-only inside the sandbox.
pub(crate) const WORKTREE_DOT_GIT: &str = ".git";
/// Worktree `.env` file overlaid with canary values in Zone C.
pub(crate) const WORKTREE_DOT_ENV: &str = ".env";
/// Prefix of the temporary empty directory used for read-only missing guards.
#[cfg(target_os = "linux")]
const EMPTY_GUARD_DIR_PREFIX: &str = "ruvi-ro-empty";

#[cfg(target_os = "linux")]
static GUARD_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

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
    /// Captured standard output bytes.
    pub stdout: Vec<u8>,
    /// Captured standard error bytes.
    pub stderr: Vec<u8>,
    /// `true` when the command exceeded its wall-clock timeout and its
    /// process tree was terminated.
    pub timed_out: bool,
}

/// Parameters for launching an agent or driver in Zone A (no `--share-net`).
#[derive(Clone, Copy, Debug)]
pub struct ZoneASpec<'a> {
    /// Isolated Git worktree for this agent.
    pub worktree: &'a Path,
    /// Common `.git` directory mounted read-only.
    pub git_common_dir: &'a Path,
    /// Per-agent private `TMPDIR`.
    pub tmp_dir: &'a Path,
    /// Directory containing only this agent's `proxy.sock` (mounted RW).
    pub proxy_socket_dir: &'a Path,
    /// Host directory holding only this agent's MCP socket, mounted read-only
    /// at [`crate::ZONE_A_MCP_DIR`]; `None` gives the agent no MCP endpoint.
    pub mcp_socket_dir: Option<&'a Path>,
    /// Host `$PATH` directories made readable and executable.
    pub path_var: Option<&'a OsStr>,
    /// Optional `$HOME` for `.cargo` and `.rustup` read/execute access.
    pub home: Option<&'a Path>,
    /// Kernel `rlimit` caps applied by the trampoline.
    pub limits: ResourceLimits,
    /// Explicit environment variables injected after `--clearenv`.
    pub extra_env: &'a [(&'a str, &'a str)],
    /// Extra host paths made readable and executable (an agent's own binary
    /// and the tools it runs that live outside `$PATH`).
    pub tool_paths: &'a [&'a Path],
    /// Host files mounted read-only at another path (`(source, destination)`),
    /// such as an agent's own login file placed in its private home.
    pub read_only_files: &'a [(&'a Path, &'a Path)],
    /// Program names whose every copy on `path_var` is covered by the
    /// trampoline's command shim; needs `mcp_socket_dir` (shims design §2.4).
    pub shimmed_programs: &'a [&'a str],
    /// Host directories hidden behind an empty read-only directory, such as
    /// git's helper directory, which holds a second copy of `git`.
    pub hidden_dirs: &'a [&'a Path],
}

impl ZoneASpec<'_> {
    /// Builds the Landlock [`SandboxPolicy`] for Zone A (`network: false`).
    #[must_use]
    pub fn policy(&self) -> SandboxPolicy {
        let mut policy = SandboxPolicy {
            network: false,
            limits: self.limits,
            ..SandboxPolicy::default()
        };
        populate_base_paths(
            &mut policy,
            self.worktree,
            self.git_common_dir,
            self.tmp_dir,
        );
        policy.write.push(self.proxy_socket_dir.to_path_buf());
        policy.proxy_socket = Some(self.proxy_socket_dir.join(DEFAULT_PROXY_SOCKET_NAME));
        append_search_and_toolchain_paths(&mut policy, self.worktree, self.path_var, self.home);
        for tool in self.tool_paths {
            policy.read.push(tool.to_path_buf());
            policy.execute.push(tool.to_path_buf());
        }
        policy.read.extend(
            self.read_only_files
                .iter()
                .map(|(_, dest)| dest.to_path_buf()),
        );
        dedup_policy(&mut policy);
        policy
    }
}

/// Parameters for running an offline build/test/lint command in Zone C.
#[derive(Clone, Copy, Debug)]
pub struct ZoneCSpec<'a> {
    /// Isolated Git worktree for this agent.
    pub worktree: &'a Path,
    /// Common `.git` directory mounted read-only.
    pub git_common_dir: &'a Path,
    /// Per-command private `TMPDIR`.
    pub tmp_dir: &'a Path,
    /// Optional isolated `CARGO_TARGET_DIR` mounted read-write.
    pub cargo_target_dir: Option<&'a Path>,
    /// Optional canary `.env` overlay mounted read-only over `<worktree>/.env`.
    pub canary_env_file: Option<&'a Path>,
    /// Host `$PATH` directories made readable and executable.
    pub path_var: Option<&'a OsStr>,
    /// Optional `$HOME` for `.cargo` and `.rustup` read/execute access.
    pub home: Option<&'a Path>,
    /// Kernel `rlimit` caps applied by the trampoline.
    pub limits: ResourceLimits,
    /// Hard wall-clock timeout before killing the `bwrap` process tree.
    pub timeout: Duration,
    /// Explicit environment variables injected after `--clearenv`.
    pub extra_env: &'a [(&'a str, &'a str)],
}

impl ZoneCSpec<'_> {
    /// Builds the Landlock [`SandboxPolicy`] for Zone C (`network: false`).
    #[must_use]
    pub fn policy(&self) -> SandboxPolicy {
        let mut policy = SandboxPolicy {
            network: false,
            limits: self.limits,
            ..SandboxPolicy::default()
        };
        populate_base_paths(
            &mut policy,
            self.worktree,
            self.git_common_dir,
            self.tmp_dir,
        );
        if let Some(target_dir) = self.cargo_target_dir {
            policy.write.push(target_dir.to_path_buf());
        }
        if let Some(canary) = self.canary_env_file {
            policy.read.push(canary.to_path_buf());
        }
        append_search_and_toolchain_paths(&mut policy, self.worktree, self.path_var, self.home);
        dedup_policy(&mut policy);
        policy
    }
}

/// `true` when `path` looks like the host mount point `bwrap` creates to guard
/// an absent protected file: a regular, empty file that nobody may write.
#[must_use]
pub fn is_mount_placeholder(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.len() == 0 && meta.permissions().readonly())
}

/// Cleans up mount-point stubs that `bwrap` had to create in a writable
/// worktree when binding read-only guards over absent paths.
#[derive(Debug, Default)]
pub struct StubGuard {
    absent_dirs: Vec<PathBuf>,
    absent_files: Vec<PathBuf>,
    empty_ro_dir: Option<PathBuf>,
}

impl StubGuard {
    pub(crate) fn push_absent_dir(&mut self, path: PathBuf) {
        self.absent_dirs.push(path);
    }

    pub(crate) fn push_absent_file(&mut self, path: PathBuf) {
        self.absent_files.push(path);
    }

    /// Removes `dir` (the empty read-only overlay source) on drop.
    pub(crate) fn own_empty_ro_dir(&mut self, dir: PathBuf) {
        self.empty_ro_dir = Some(dir);
    }

    /// Paths of absent directories tracked for post-exit cleanup.
    #[must_use]
    pub fn absent_dirs(&self) -> &[PathBuf] {
        &self.absent_dirs
    }

    /// Paths of absent files tracked for post-exit cleanup.
    #[must_use]
    pub fn absent_files(&self) -> &[PathBuf] {
        &self.absent_files
    }
}

impl Drop for StubGuard {
    fn drop(&mut self) {
        for file in &self.absent_files {
            if let Ok(meta) = fs::symlink_metadata(file)
                && meta.file_type().is_file()
                && meta.len() == 0
            {
                let _ = fs::remove_file(file);
            }
        }
        for dir in &self.absent_dirs {
            if let Ok(meta) = fs::symlink_metadata(dir)
                && meta.file_type().is_dir()
            {
                // `remove_dir` removes only empty directories, never recursive.
                let _ = fs::remove_dir(dir);
            }
        }
        if let Some(empty) = self.empty_ro_dir.take() {
            let _ = fs::remove_dir(empty);
        }
    }
}

/// Launches Zone A and Zone C commands inside top-level `bwrap --unshare-all`
/// wrapped around the Landlock trampoline (`<trampoline> sandbox-exec ...`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneLauncher {
    /// Executable providing `sandbox-exec` (`ruvi-harnessd` or `ruvi-harness`).
    pub trampoline: PathBuf,
    /// Resolved `bwrap` binary path, if available on `$PATH`.
    pub bubblewrap: Option<PathBuf>,
}

impl ZoneLauncher {
    /// Creates a launcher resolving `bwrap` from `path_var`.
    #[must_use]
    pub fn new(trampoline: PathBuf, path_var: Option<&OsStr>) -> Self {
        Self {
            trampoline,
            bubblewrap: find_executable(BUBBLEWRAP_PROGRAM, path_var),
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
        if let Some(mcp_dir) = spec.mcp_socket_dir {
            read_only.push((mcp_dir, Path::new(crate::ZONE_A_MCP_DIR)));
            // The agent starts `<trampoline> mcp-bridge` as its MCP server.
            policy.read.push(self.trampoline.clone());
            policy.execute.push(self.trampoline.clone());
        }
        let inputs = LaunchInputs {
            policy: &policy,
            worktree: spec.worktree,
            tmp_dir: spec.tmp_dir,
            cargo_target_dir: None,
            canary_env_file: None,
            path_var: spec.path_var,
            extra_env: spec.extra_env,
            read_only_files: &read_only,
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
            tmp_dir: spec.tmp_dir,
            cargo_target_dir: spec.cargo_target_dir,
            canary_env_file: spec.canary_env_file,
            path_var: spec.path_var,
            extra_env: spec.extra_env,
            read_only_files: &[],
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
        let bwrap_bin = self
            .bubblewrap
            .as_ref()
            .ok_or(SandboxError::BubblewrapMissing)?;
        let empty_ro_dir = create_empty_guard_dir()?;
        let policy = spec.policy();
        let inputs = LaunchInputs {
            policy: &policy,
            worktree: spec.worktree,
            tmp_dir: spec.tmp_dir,
            cargo_target_dir: spec.cargo_target_dir,
            canary_env_file: spec.canary_env_file,
            path_var: spec.path_var,
            extra_env: spec.extra_env,
            read_only_files: &[],
            empty_ro_dir: &empty_ro_dir,
        };
        let (bwrap_args, mut guard) = build_bwrap_args(&self.trampoline, &inputs, program, args)?;
        guard.own_empty_ro_dir(empty_ro_dir);

        let mut command = std::process::Command::new(bwrap_bin);
        command
            .args(&bwrap_args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let outcome = wait_with_timeout(command, spec.timeout)?;
        drop(guard);
        Ok(outcome)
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

#[cfg(target_os = "linux")]
pub(crate) fn create_empty_guard_dir() -> io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    use std::sync::atomic::Ordering;
    let seq = GUARD_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "{EMPTY_GUARD_DIR_PREFIX}-{}-{seq}",
        std::process::id()
    ));
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o500);
    builder.create(&path)?;
    Ok(path)
}

#[cfg(target_os = "linux")]
fn wait_with_timeout(
    mut command: std::process::Command,
    timeout: Duration,
) -> io::Result<RunOutcome> {
    use std::io::Read;
    use std::time::Instant;
    let mut child = command.spawn()?;
    let mut stdout_pipe = child.stdout.take().expect("piped stdout");
    let mut stderr_pipe = child.stderr.take().expect("piped stderr");
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            let _ = child.kill();
            break child.wait()?;
        }
        std::thread::sleep(TIMEOUT_POLL_INTERVAL);
    };
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    Ok(RunOutcome {
        exit_code: if timed_out { None } else { status.code() },
        stdout,
        stderr,
        timed_out,
    })
}

pub(crate) fn find_executable(name: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let path_var = path_var?;
    for dir in std::env::split_paths(path_var) {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
#[path = "bwrap_tests.rs"]
mod tests;
