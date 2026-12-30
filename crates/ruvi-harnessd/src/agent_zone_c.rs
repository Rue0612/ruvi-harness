//! Runs an agent's console commands (`shell_cargo`, `shell_git`) for real:
//! offline in Zone C (a sandbox of Ruvi's service), one global console
//! lease per command and a fresh private `TMPDIR` each time.

use std::ffi::{OsStr, OsString};
use std::fmt::{Debug, Write as _};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use collective::compact::clean_line;
use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use ruvi_harness_sandbox::{
    DEFAULT_CONSOLE_FSIZE_BYTES, ResourceLimits, RunStop, Sandboxes, WorktreeSecretIndex, ZoneCSpec,
};

use crate::worktrees::AgentGit;
use crate::worktrees::closed::delete;

/// Where programs keep what they can make again, and its directory in the
/// command's `TMPDIR` (decision `0073`). The user's own is out of reach, and
/// many programs fail without one.
const CACHE_ENV: &str = "XDG_CACHE_HOME";
const CACHE_DIR: &str = "cache";
/// Prefix of each command's private temporary directory.
const COMMAND_DIR_PREFIX: &str = "cmd-";
/// Prefix of the directory for the files a command gets in place of those of
/// the worktree. It is not in the temporary one, which the command can change.
const FIXED_DIR_PREFIX: &str = "fixed-";
/// Rights on such a file. It may be a script.
const FIXED_FILE_MODE: u32 = 0o500;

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

/// What one console command produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConsoleRun {
    /// Exit code, or `None` when killed by a signal or the timeout.
    pub exit_code: Option<i32>,
    /// Standard output, lossily decoded.
    pub stdout: String,
    /// Standard error, lossily decoded.
    pub stderr: String,
    /// The run hit its wall-clock timeout.
    pub timed_out: bool,
}

/// A run's exit and its standard output's exact bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawRun {
    /// Exit code, or `None` when killed by a signal or the timeout.
    pub exit_code: Option<i32>,
    /// Standard output, as written.
    pub stdout: Vec<u8>,
    /// Standard error, as written.
    pub stderr: Vec<u8>,
    /// The run hit its wall-clock timeout.
    pub timed_out: bool,
}

/// Runs one program with exactly the given arguments in the agent's Zone C.
pub trait CommandConsole: Send + Sync + Debug {
    /// Runs the program with `args` at the worktree root; `Err` is a line for
    /// the agent.
    ///
    /// # Errors
    /// When the run could not start (quota, sandbox).
    fn run(&self, args: &[String]) -> Result<ConsoleRun, String>;
}

/// `_meta` key of a console tool result carrying the command's exit status
/// (a number, or `null` after a signal or the time limit), for the shims.
pub const EXIT_CODE_META: &str = "ruvi-harness/exitCode";

/// Marks every line saying that a console command never started (no lease,
/// no scratch directory, no sandbox), so the flight recorder can tell it
/// from a refusal.
pub const NOT_STARTED: &str = " could not start: ";

/// Why no command starts for an agent that was stopped.
const AGENT_STOPPED: &str = "the agent was stopped";

/// The compact answer of a console tool and the full text it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellAnswer {
    /// What the agent reads first.
    pub compact: String,
    /// Everything the command wrote, for `output_read`.
    pub full: String,
    /// The command's exit status; `None` when a signal or the time limit
    /// ended it.
    pub exit_code: Option<i32>,
}

/// Where one agent's console commands run. Shared by its console tools.
#[derive(Debug)]
pub struct ZoneCCommand {
    /// Builds and runs the sandbox.
    pub sandboxes: Sandboxes,
    /// Console quota.
    pub leases: Arc<dyn CommandLeases>,
    /// The agent's task id, which holds the leases.
    pub task_id: String,
    /// The agent's worktree, where commands run.
    pub worktree: PathBuf,
    /// The worktree's own git directory, mounted read-only.
    pub git: AgentGit,
    /// Parent of the per-command temporary directories.
    pub console_dir: PathBuf,
    /// Optional canary `.env` overlay mounted read-only over `<worktree>/.env`.
    pub canary_env_file: Option<PathBuf>,
    /// The daemon's `PATH`.
    pub path_var: Option<OsString>,
    /// Numbers the temporary directories.
    pub seq: AtomicU64,
    /// Ends the agent's commands when the agent is stopped.
    pub stop: RunStop,
    /// Optional per-worktree secret-file index shared with Zone A.
    pub secret_index: Option<Arc<WorktreeSecretIndex>>,
}

/// What differs between the programs a [`ZoneCCommand`] runs.
#[derive(Clone, Copy, Debug)]
pub struct CommandSetup<'a> {
    /// Program name, resolved from the daemon's `PATH`.
    pub program: &'a str,
    /// A directory kept between commands and mounted read-write.
    pub target_dir: Option<&'a Path>,
    /// Home whose `.cargo` and `.rustup` the program may read.
    pub home: Option<&'a Path>,
    /// Texts that stand at a path of the worktree, relative to it, in place of
    /// the file there. The program can't change them.
    pub fixed: &'a [(&'a str, &'a str)],
    /// Environment set after Zone C clears it.
    pub env: &'a [(&'a str, &'a str)],
    /// Wall-clock limit of one run.
    pub timeout: Duration,
}

/// Returns its console lease when dropped, whatever happens to the run.
struct LeaseGuard {
    leases: Arc<dyn CommandLeases>,
    lease_id: u64,
}

impl Drop for LeaseGuard {
    fn drop(&mut self) {
        self.leases.release(self.lease_id);
    }
}

/// The files of one command that stand in place of those of the worktree,
/// deleted when dropped.
struct FixedFiles {
    dir: PathBuf,
    /// Each file, and where it stands.
    files: Vec<(PathBuf, PathBuf)>,
}

impl Drop for FixedFiles {
    fn drop(&mut self) {
        let _ = delete(&self.dir);
    }
}

impl ZoneCCommand {
    /// Runs `setup.program` with `args` under one console lease, in a fresh
    /// temporary directory that is removed afterwards.
    ///
    /// # Errors
    /// A line for the agent when the run could not start.
    pub fn run(&self, setup: &CommandSetup<'_>, args: &[String]) -> Result<ConsoleRun, String> {
        let outcome = self.run_bytes(setup, args)?;
        Ok(ConsoleRun {
            exit_code: outcome.exit_code,
            stdout: String::from_utf8_lossy(&outcome.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&outcome.stderr).into_owned(),
            timed_out: outcome.timed_out,
        })
    }

    /// Like [`Self::run`], with the output's exact bytes, for a reader that
    /// must tell text from bytes that are not UTF-8.
    ///
    /// # Errors
    /// A line for the agent when the run could not start.
    pub fn run_bytes(&self, setup: &CommandSetup<'_>, args: &[String]) -> Result<RawRun, String> {
        if self.stop.is_stopped() {
            return Err(format!("{}{NOT_STARTED}{AGENT_STOPPED}", setup.program));
        }
        self.run_until(setup, args, None, &self.stop)
    }

    /// Like [`Self::run_bytes`], with `input` as the program's standard
    /// input when given. For the short steps of a file edit: stopping the
    /// agent does not end them, so an edit never leaves its temporary file.
    ///
    /// # Errors
    /// A line for the agent when the run could not start.
    pub fn run_with_input(
        &self,
        setup: &CommandSetup<'_>,
        args: &[String],
        input: Option<&[u8]>,
    ) -> Result<RawRun, String> {
        self.run_until(setup, args, input, &RunStop::default())
    }

    /// A directory that no other command has or had: another console may use
    /// the same parent at the same time, and a daemon that died left some
    /// there.
    fn new_dir(&self, prefix: &str) -> std::io::Result<PathBuf> {
        ensure_private_dir(&self.console_dir)?;
        loop {
            let seq = self.seq.fetch_add(1, Ordering::Relaxed);
            let dir = self.console_dir.join(format!("{prefix}{seq}"));
            match fs::create_dir(&dir) {
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err),
                Ok(()) => return ensure_private_dir(&dir).map(|()| dir),
            }
        }
    }

    /// Writes `texts` in a new directory. `None` when there are none.
    fn fix(&self, texts: &[(&str, &str)]) -> std::io::Result<Option<FixedFiles>> {
        if texts.is_empty() {
            return Ok(None);
        }
        let dir = self.new_dir(FIXED_DIR_PREFIX)?;
        let mut fixed = FixedFiles {
            dir,
            files: Vec::new(),
        };
        for (number, (path, text)) in texts.iter().enumerate() {
            let source = fixed.dir.join(number.to_string());
            fs::write(&source, text)?;
            fs::set_permissions(&source, fs::Permissions::from_mode(FIXED_FILE_MODE))?;
            fixed.files.push((source, self.worktree.join(path)));
        }
        Ok(Some(fixed))
    }

    fn run_until(
        &self,
        setup: &CommandSetup<'_>,
        args: &[String],
        input: Option<&[u8]>,
        stop: &RunStop,
    ) -> Result<RawRun, String> {
        let program = setup.program;
        let _lease = self.lease(program)?;
        let not_started = |err| format!("{program}{NOT_STARTED}{err}");
        let fixed = self.fix(setup.fixed).map_err(not_started)?;
        let tmp_dir = self.tmp_dir(setup).map_err(not_started)?;
        let fixed = fixed.as_ref().map_or(&[][..], |fixed| &fixed.files);
        let os_args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let program_name = OsStr::new(program);
        let outcome = self.with_spec(setup, &tmp_dir, fixed, |spec| {
            self.sandboxes
                .run_zone_c_until(spec, program_name, &os_args, input, stop)
        });
        let _ = delete(&tmp_dir);
        let outcome = outcome.map_err(|err| format!("{program}{NOT_STARTED}{err}"))?;
        Ok(RawRun {
            exit_code: outcome.exit_code,
            stdout: outcome.stdout,
            stderr: outcome.stderr,
            timed_out: outcome.timed_out,
        })
    }

    /// One console lease for `program`, returned when dropped.
    fn lease(&self, program: &str) -> Result<LeaseGuard, String> {
        let lease_id = self
            .leases
            .acquire(&self.task_id)
            .map_err(|err| format!("{program}{NOT_STARTED}{err}"))?;
        Ok(LeaseGuard {
            leases: Arc::clone(&self.leases),
            lease_id,
        })
    }

    /// A new temporary directory for `setup`, and the directory it keeps.
    fn tmp_dir(&self, setup: &CommandSetup<'_>) -> std::io::Result<PathBuf> {
        let tmp_dir = self.new_dir(COMMAND_DIR_PREFIX)?;
        ensure_private_dir(&tmp_dir.join(CACHE_DIR))?;
        setup.target_dir.map_or(Ok(()), ensure_private_dir)?;
        Ok(tmp_dir)
    }

    /// Gives `start` what `setup` may see and do with `tmp_dir`.
    fn with_spec<T>(
        &self,
        setup: &CommandSetup<'_>,
        tmp_dir: &Path,
        fixed_files: &[(PathBuf, PathBuf)],
        start: impl FnOnce(&ZoneCSpec<'_>) -> T,
    ) -> T {
        let canary_env_file = self
            .canary_env_file
            .as_deref()
            .filter(|path| fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file()));
        let mut env = setup.env.to_vec();
        let mut spec = ZoneCSpec {
            worktree: &self.worktree,
            git: self.git.zone(),
            tmp_dir,
            cargo_target_dir: setup.target_dir,
            canary_env_file,
            fixed_files,
            path_var: self.path_var.as_deref(),
            home: setup.home,
            limits: ResourceLimits::console_defaults(),
            timeout: setup.timeout,
            extra_env: &[],
            secret_index: self.secret_index.as_deref(),
        };
        let cache_inside = spec.tmp_inside().join(CACHE_DIR);
        env.extend(cache_inside.to_str().map(|dir| (CACHE_ENV, dir)));
        spec.extra_env = &env;
        start(&spec)
    }
}

/// How the run ended, as one line naming `program`.
#[must_use]
pub fn status_line(program: &str, run: &ConsoleRun) -> String {
    if run.timed_out {
        format!("{program} was stopped at its time limit")
    } else {
        run.exit_code.map_or_else(
            || format!("{program} was killed by a signal"),
            |code| format!("{program} exited with status {code}"),
        )
    }
}

/// How a compiler, a shell and Cargo say that a program was stopped for
/// writing a file above the limit.
const FILE_LIMIT_TEXTS: [&str; 2] = ["File size limit exceeded", "file size limit exceeded"];

/// Whether a failed run says that the system stopped a program for writing a
/// file above the limit. A linker's own error is hard to read.
fn passed_file_limit(run: &ConsoleRun) -> bool {
    run.exit_code != Some(0)
        && [&run.stdout, &run.stderr]
            .into_iter()
            .any(|text| FILE_LIMIT_TEXTS.iter().any(|told| text.contains(told)))
}

/// `body`, then the status line, then the full text for `output_read`.
#[must_use]
pub fn answer_with(program: &str, body: &str, run: &ConsoleRun) -> ShellAnswer {
    let separator = if body.is_empty() { "" } else { "\n" };
    let too_big = if passed_file_limit(run) {
        format!(
            "\n[a file passed the sandbox's limit of {} MiB for each file, so it was not written]",
            DEFAULT_CONSOLE_FSIZE_BYTES >> 20
        )
    } else {
        String::new()
    };
    ShellAnswer {
        compact: format!("{body}{too_big}{separator}{}", status_line(program, run)),
        full: format!("{}{}", run.stdout, run.stderr),
        exit_code: if run.timed_out { None } else { run.exit_code },
    }
}

/// The first `max` non-empty lines of plain output, cleaned.
#[must_use]
pub fn plain_lines(text: &str, max: usize) -> String {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .take(max)
        .map(clean_line)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The first `max` lines of all the run wrote, and how many more there are.
#[must_use]
pub fn first_lines(run: &ConsoleRun, max: usize) -> String {
    let text = format!("{}\n{}", run.stdout, run.stderr);
    let mut body = plain_lines(&text, max);
    let total = text.lines().filter(|line| !line.trim().is_empty()).count();
    if total > max {
        let _ = write!(body, "\n[{} more lines in the full output]", total - max);
    }
    body
}

/// `args` (`{ "args": [...] }`) as strings, or the line the agent reads.
///
/// # Errors
/// When `args` is missing or holds a non-string.
pub fn string_args(tool: &str, arguments: &serde_json::Value) -> Result<Vec<String>, String> {
    arguments
        .get("args")
        .and_then(serde_json::Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
        })
        .ok_or_else(|| format!("{tool} requires `args`, an array of strings"))
}

#[path = "agent_zone_c_open.rs"]
mod open;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_above_the_limit_is_told() {
        let told = |exit_code, stderr: &str| {
            let run = ConsoleRun {
                exit_code: Some(exit_code),
                stderr: stderr.to_owned(),
                ..ConsoleRun::default()
            };
            answer_with("cargo", "", &run).compact.contains("256 MiB")
        };
        let linker =
            "collect2: fatal error: ld terminated with signal 25 [File size limit exceeded]";
        assert!(told(101, linker));
        assert!(told(101, "(signal: 25, SIGXFSZ: file size limit exceeded)"));
        assert!(!told(101, "error[E0308]"));
        assert!(!told(0, linker));
    }
}
