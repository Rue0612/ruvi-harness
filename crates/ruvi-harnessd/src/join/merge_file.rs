//! Confined `git merge-file` runner (`docs/collective-design.md` §8,
//! `AGENTS.md` rule 10).
//!
//! Runs `git merge-file -p -q` inside `bwrap --unshare-all` + the daemon's
//! `sandbox-exec` Landlock/seccomp trampoline, completely outside any Git
//! repository. The three input blobs are written into a fresh private `0700`
//! staging directory mounted **read-only**, nothing is writable except
//! `/dev/null`, network is disabled, environment is cleared to safe git
//! variables, stdout is capped, and a [`Watchdog`] enforces the deadline.

use std::ffi::OsString;
use std::fs::{self, DirBuilder};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use collective::private_fs::{create_private_dir, private_options};
use ruvi_harness_sandbox::{
    Bubblewrap, DEFAULT_CONSOLE_NOFILE, DEVICE_READ_PATHS, DEVICE_WRITE_PATHS, HelperSpec,
    LOADER_DIRS, NO_GLOBAL_CONFIG, REPORT_PREFIX, ResourceLimits, SYSTEM_READ_DIRS, SandboxPolicy,
    helper_bwrap_args,
};

use super::{DEFAULT_MAX_JOIN_BYTES, JoinError, LineMergeOutcome, LineMerger};
use crate::git_reader::{Watchdog, find_git};

/// CPU seconds one `git merge-file` process may use before the kernel stops it.
pub const MERGE_CPU_SECS: u64 = 30;
/// Default wall-clock deadline for one 3-way line merge.
pub const DEFAULT_MERGE_TIMEOUT: Duration = Duration::from_secs(10);
/// Bytes of stderr kept for error diagnostics; the rest is drained unread.
const MAX_STDERR_BYTES: usize = 1024;
/// Maximum conflict exit code defined by `git merge-file` (clamped at 127).
const MAX_CONFLICT_EXIT: i32 = 127;
/// Opening conflict marker line written by `git merge-file -p -q -- current base other`.
const CONFLICT_MARKER_LINE: &[u8] = b"<<<<<<< current";
/// Working directory of the `bwrap` launcher itself.
const LAUNCHER_WORKING_DIR: &str = "/";
/// Fixed staging filenames inside the private `0700` staging directory.
const CURRENT_FILE: &str = "current";
const BASE_FILE: &str = "base";
const OTHER_FILE: &str = "other";
/// Prefix for per-invocation private staging directories.
const STAGING_PREFIX: &str = "merge-";
/// Maximum attempts to allocate a fresh private staging directory name.
const MAX_STAGING_ATTEMPTS: usize = 64;

/// Git switches before `merge-file`: disable hooks, attributes, fsmonitor,
/// locks, replace refs, and custom conflict styles even if anything ever
/// pointed at a repository.
const SAFETY_ARGS: &[&str] = &[
    "--no-replace-objects",
    "--no-optional-locks",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.attributesFile=/dev/null",
    "-c",
    "merge.conflictStyle=merge",
];

/// Fixed `merge-file` invocation in exact `git merge-file <current> <base> <other>` order.
const MERGE_FILE_ARGS: &[&str] = &[
    "merge-file",
    "-p",
    "-q",
    "--",
    CURRENT_FILE,
    BASE_FILE,
    OTHER_FILE,
];

/// The base environment variables passed to confined `git merge-file`.
const MERGE_ENV: &[(&str, &str)] = &[
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_GLOBAL", NO_GLOBAL_CONFIG),
    ("GIT_ATTR_NOSYSTEM", "1"),
    ("GIT_NO_REPLACE_OBJECTS", "1"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("LC_ALL", "C"),
];

static STAGING_SEQ: AtomicU64 = AtomicU64::new(0);

/// Sandbox parameters for running `git merge-file` confined outside any repo.
#[derive(Clone, Debug)]
pub struct MergeFileSandbox {
    /// The host's `bwrap`.
    pub bubblewrap: Bubblewrap,
    /// Program that understands `sandbox-exec` (the daemon's own executable).
    pub trampoline: PathBuf,
    /// Absolute path of `git`.
    pub git: PathBuf,
}

impl MergeFileSandbox {
    /// Builds the allow list for one `git merge-file` run reading `staging_dir`
    /// read-only and writing nothing except `/dev/null`.
    #[must_use]
    pub fn policy(&self, staging_dir: &Path) -> SandboxPolicy {
        let paths = |list: &[&str]| list.iter().map(PathBuf::from).collect::<Vec<_>>();
        let mut read = paths(SYSTEM_READ_DIRS);
        read.extend(paths(DEVICE_READ_PATHS));
        read.push(staging_dir.to_path_buf());
        let mut execute = paths(LOADER_DIRS);
        execute.push(self.git.clone());
        SandboxPolicy {
            read,
            write: paths(DEVICE_WRITE_PATHS),
            execute,
            network: false,
            proxy_socket: None,
            callback_socket: None,
            limits: ResourceLimits {
                cpu_secs: Some(MERGE_CPU_SECS),
                nofile: Some(DEFAULT_CONSOLE_NOFILE),
                ..ResourceLimits::default()
            },
        }
    }

    /// Builds a confined `git merge-file -p -q -- current base other` command
    /// with `staging_dir` mounted read-only as its working directory.
    #[must_use]
    pub fn command(&self, staging_dir: &Path) -> Command {
        let git_args: Vec<OsString> = SAFETY_ARGS
            .iter()
            .chain(MERGE_FILE_ARGS)
            .map(OsString::from)
            .collect();
        let mut env: Vec<(&str, &str)> = MERGE_ENV.to_vec();
        if let Some(ceiling) = staging_dir
            .parent()
            .and_then(Path::to_str)
            .filter(|path| !path.is_empty())
        {
            env.push(("GIT_CEILING_DIRECTORIES", ceiling));
        }
        let policy = self.policy(staging_dir);
        let spec = HelperSpec {
            policy: &policy,
            working_dir: staging_dir,
            env: &env,
        };
        let mut command = self.bubblewrap.command();
        command
            .args(helper_bwrap_args(
                &self.trampoline,
                &spec,
                self.git.as_os_str(),
                &git_args,
            ))
            .current_dir(LAUNCHER_WORKING_DIR)
            .env_clear();
        command
    }
}

/// Confined 3-way line merger running `git merge-file -p` via `bwrap` and
/// `sandbox-exec` outside any Git repository.
#[derive(Clone, Debug)]
pub struct ConfinedMergeFile {
    sandbox: MergeFileSandbox,
    staging_root: PathBuf,
    max_stdout_bytes: usize,
    timeout: Duration,
}

impl ConfinedMergeFile {
    /// Looks up `git` and `bwrap` in `$PATH` and uses default size and time caps.
    pub fn new(trampoline: PathBuf, staging_root: PathBuf) -> Result<Self, JoinError> {
        let path_var = std::env::var_os("PATH");
        let git = find_git(path_var.as_deref()).ok_or(JoinError::GitNotFound)?;
        let bubblewrap =
            Bubblewrap::find(path_var.as_deref()).ok_or(JoinError::BubblewrapNotFound)?;
        Ok(Self::from_sandbox(
            MergeFileSandbox {
                bubblewrap,
                trampoline,
                git,
            },
            staging_root,
        ))
    }

    /// Creates a merger from an explicit [`MergeFileSandbox`] and staging root.
    #[must_use]
    pub fn from_sandbox(sandbox: MergeFileSandbox, staging_root: PathBuf) -> Self {
        Self {
            sandbox,
            staging_root,
            max_stdout_bytes: DEFAULT_MAX_JOIN_BYTES,
            timeout: DEFAULT_MERGE_TIMEOUT,
        }
    }

    /// Sets the maximum stdout byte cap accepted from `git merge-file`.
    #[must_use]
    pub fn with_max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_stdout_bytes = max_bytes;
        self
    }

    /// Sets the wall-clock deadline for one `git merge-file` invocation.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The underlying confinement specification.
    #[must_use]
    pub const fn sandbox(&self) -> &MergeFileSandbox {
        &self.sandbox
    }

    fn run_in_staging(
        &self,
        staging_dir: &Path,
        base: &[u8],
        current: &[u8],
        other: &[u8],
    ) -> Result<LineMergeOutcome, JoinError> {
        write_private_file(&staging_dir.join(CURRENT_FILE), current)?;
        write_private_file(&staging_dir.join(BASE_FILE), base)?;
        write_private_file(&staging_dir.join(OTHER_FILE), other)?;
        let command = self.sandbox.command(staging_dir);
        run_merge_command(command, self.max_stdout_bytes, self.timeout)
    }
}

impl LineMerger for ConfinedMergeFile {
    fn merge_3way(
        &self,
        base: &[u8],
        current: &[u8],
        other: &[u8],
    ) -> Result<LineMergeOutcome, JoinError> {
        let staging_dir = create_staging_dir(&self.staging_root).map_err(JoinError::Staging)?;
        let result = self.run_in_staging(&staging_dir, base, current, other);
        let _ = fs::remove_dir_all(&staging_dir);
        result
    }
}

/// Runs a prepared `git merge-file` command with stdout cap and watchdog.
fn run_merge_command(
    mut command: Command,
    max_stdout: usize,
    timeout: Duration,
) -> Result<LineMergeOutcome, JoinError> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(JoinError::MergeSpawn)?;
    let pipes = (child.stdout.take(), child.stderr.take());
    let watchdog = Watchdog::spawn(child);
    let (Some(stdout), Some(stderr)) = pipes else {
        return Err(JoinError::MergeFailed {
            detail: "no output pipes".to_owned(),
        });
    };
    watchdog.arm(timeout);
    let stderr_reader = std::thread::spawn(move || read_capped(stderr, MAX_STDERR_BYTES));
    let mut output = Vec::new();
    let limit = u64::try_from(max_stdout)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let read = stdout.take(limit).read_to_end(&mut output);
    if output.len() > max_stdout {
        drop(watchdog);
        let _ = stderr_reader.join();
        return Ok(LineMergeOutcome::TooLarge);
    }
    let finished = watchdog.finish();
    let stderr = stderr_reader.join().unwrap_or_default();
    if finished.expired {
        return Err(JoinError::MergeTimeout);
    }
    if let Err(err) = read {
        return Err(JoinError::MergeFailed {
            detail: err.to_string(),
        });
    }
    let code = finished.status.and_then(|status| status.code());
    classify_exit_code(code, output, &stderr)
}

/// Maps `git merge-file -p -q` exit status, stdout, and stderr into a
/// fail-closed [`LineMergeOutcome`].
///
/// `git merge-file` encodes conflict counts in exit codes `1..=127` (including
/// `125`). Sandbox trampoline errors (`ruvi-harness sandbox: error:`), `bwrap`
/// failures (empty stdout), and any non-conflict output lacking a
/// `<<<<<<< current` marker line are always reported as
/// [`JoinError::MergeFailed`] rather than misclassified as benign line
/// conflicts.
pub(crate) fn classify_exit_code(
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: &str,
) -> Result<LineMergeOutcome, JoinError> {
    let sandbox_err = format!("{REPORT_PREFIX} error:");
    if stderr.contains(&sandbox_err) {
        return Err(JoinError::MergeFailed {
            detail: format!("exit {code:?}: {}", stderr.trim()),
        });
    }
    match code {
        Some(0) => Ok(LineMergeOutcome::Clean(stdout)),
        Some(c) if (1..=MAX_CONFLICT_EXIT).contains(&c) && has_conflict_marker(&stdout) => {
            Ok(LineMergeOutcome::Conflict)
        }
        other => {
            let status = other.map_or_else(
                || "terminated by signal".to_owned(),
                |c| format!("exit {c}"),
            );
            let detail = if stderr.trim().is_empty() {
                status
            } else {
                format!("{status}: {}", stderr.trim())
            };
            Err(JoinError::MergeFailed { detail })
        }
    }
}

/// Returns `true` when `stdout` contains a `git merge-file` opening conflict
/// marker line (`<<<<<<< current`), tolerating optional `\r` line endings.
fn has_conflict_marker(stdout: &[u8]) -> bool {
    stdout
        .split(|&byte| byte == b'\n')
        .any(|line| line.strip_suffix(b"\r").unwrap_or(line) == CONFLICT_MARKER_LINE)
}

/// Allocates a fresh owner-only (`0700`) staging directory under `root`.
fn create_staging_dir(root: &Path) -> io::Result<PathBuf> {
    create_private_dir(root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            root,
            fs::Permissions::from_mode(collective::private_fs::PRIVATE_DIR_MODE),
        )?;
    }
    let pid = std::process::id();
    for _ in 0..MAX_STAGING_ATTEMPTS {
        let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = root.join(format!("{STAGING_PREFIX}{pid}-{seq}"));
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(collective::private_fs::PRIVATE_DIR_MODE);
        }
        match builder.create(&candidate) {
            Ok(()) => return fs::canonicalize(&candidate),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate unique merge staging directory",
    ))
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), JoinError> {
    let mut file = private_options()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(JoinError::Staging)?;
    file.write_all(bytes).map_err(JoinError::Staging)?;
    file.flush().map_err(JoinError::Staging)
}

fn read_capped(mut reader: impl Read, max: usize) -> String {
    let mut kept = Vec::new();
    let limit = u64::try_from(max).unwrap_or(u64::MAX);
    let _ = reader.by_ref().take(limit).read_to_end(&mut kept);
    let _ = io::copy(&mut reader, &mut io::sink());
    String::from_utf8_lossy(&kept).into_owned()
}

#[cfg(test)]
#[path = "merge_file_tests.rs"]
mod tests;
