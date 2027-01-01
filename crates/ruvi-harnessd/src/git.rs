//! Running `git` safely from the harness daemon.
//!
//! Every call disables repository hooks and `core.fsmonitor`, never enters
//! submodules, reads no global config, never prompts, and returns git's trimmed stdout or a [`GitError`]
//! with its stderr. A repository whose own config names a program gets no
//! call at all (see [`crate::git_config`]). A call that does not end in time is
//! stopped (see `git_run.rs`). Calls that touch an agent's worktree name its git
//! directory and work tree explicitly (see [`Git::in_worktree`]): the `.git`
//! file inside a worktree is written by the agent, so it is never trusted to
//! say where the repository is.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub use ruvi_harness_sandbox::NO_GLOBAL_CONFIG;

use crate::computer;
use crate::git_config::{LIST_ARGS, ProgramSetting, program_setting};
use crate::git_run;
pub use crate::git_run::Late;

/// `core.hooksPath` while the harness runs git: repository hooks never run.
const NO_HOOKS: &str = "core.hooksPath=/dev/null";
/// `core.fsmonitor` while the harness runs git: a file system monitor program
/// set in the repository's config never runs.
const NO_FSMONITOR: &str = "core.fsmonitor=false";
/// `core.pager` override so repository config cannot spawn an arbitrary pager.
const NO_PAGER_CONFIG: &str = "core.pager=cat";
/// `protocol.allow` override so local daemon git calls never invoke remote
/// transport helpers.
const NO_PROTOCOL: &str = "protocol.allow=never";
/// Git's cleaning by itself, off: it removes the records of worktrees that this
/// process can't see, and writes in the `.git` directory itself.
const NO_AUTO_GC: &str = "gc.auto=0";
/// The same, for the command that newer versions of git start instead.
const NO_AUTO_MAINTENANCE: &str = "maintenance.auto=false";
/// Git's memory of solved conflicts, off: it is a directory of `.git` itself.
const NO_RERERE: &str = "rerere.enabled=false";
/// Records of worktrees with whole paths, not relative ones: those make git
/// change the project's config.
const NO_RELATIVE_PATHS: &str = "worktree.useRelativePaths=false";
/// `HEAD` as a file and not a link.
const NO_SYMLINK_REFS: &str = "core.preferSymlinkRefs=false";
/// CLI flag disabling git's pager.
const NO_PAGER_FLAG: &str = "--no-pager";
/// The git program, looked up in `$PATH`.
const GIT_PROGRAM: &str = "git";
/// `submodule.recurse` while the harness runs git: no command follows a
/// repository inside the worktree, whose config the agent can write.
const NO_RECURSE: &str = "submodule.recurse=false";
/// Exit status of `git check-ignore` for a path that is ignored.
const EXIT_IGNORED: i32 = 0;
/// Exit status of `git check-ignore` for a path that is not ignored.
const EXIT_NOT_IGNORED: i32 = 1;
/// Names the index git uses in place of its own.
pub(crate) const INDEX_ENV: &str = "GIT_INDEX_FILE";
/// Start of a path given to `git check-ignore`, so that it never reads one
/// as a pattern.
const HERE: &str = "./";
/// Required directory name of a non-bare repository's shared git directory.
const DOT_GIT: &str = ".git";

/// A failed git call.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GitError {
    /// Git ran and failed, or could not run.
    #[error("git {command}: {message}")]
    Failed {
        /// The git arguments that failed.
        command: String,
        /// What git printed on stderr, or why it could not run.
        message: String,
    },
    /// Git did not end in time, so it was stopped, and answered nothing.
    #[error("git {command} was stopped: {why}")]
    Late {
        /// The git command.
        command: String,
        /// What it did wrong.
        why: Late,
    },
    /// Git was not started, because the repository's config names a program.
    #[error(transparent)]
    Refused(#[from] ProgramSetting),
}

impl GitError {
    /// Whether git was stopped before it could answer. A call that asks
    /// something with its exit status has no answer then, not even a no.
    pub(crate) const fn is_late(&self) -> bool {
        matches!(self, Self::Late { .. })
    }
}

/// Where a git command runs.
#[derive(Clone, Debug)]
pub enum Git {
    /// Inside a directory, letting git find its repository (`git -C dir`).
    In(PathBuf),
    /// Against an agent worktree, with its git directory named explicitly.
    Worktree {
        /// The worktree's own git directory (`<common>/worktrees/<name>`).
        git_dir: PathBuf,
        /// The worktree's files.
        work_tree: PathBuf,
        /// Used in place of the index in `git_dir`.
        index: Option<PathBuf>,
    },
}

impl Git {
    /// Git run inside `dir`.
    #[must_use]
    pub fn in_dir(dir: &Path) -> Self {
        Self::In(dir.to_path_buf())
    }

    /// Git run against the worktree at `work_tree`, whose git directory is
    /// `git_dir`.
    #[must_use]
    pub fn in_worktree(git_dir: &Path, work_tree: &Path) -> Self {
        Self::Worktree {
            git_dir: git_dir.to_path_buf(),
            work_tree: work_tree.to_path_buf(),
            index: None,
        }
    }

    /// Like [`Self::in_worktree`], with the index at `index`.
    pub(crate) fn with_index(git_dir: &Path, work_tree: &Path, index: &Path) -> Self {
        Self::Worktree {
            git_dir: git_dir.to_path_buf(),
            work_tree: work_tree.to_path_buf(),
            index: Some(index.to_path_buf()),
        }
    }

    /// Runs `git <args>` like [`Self::start`], unless the repository's config
    /// names a program. Every call checks it, since it can change at any time.
    fn execute(&self, args: &[&str], env: &[(&str, &str)]) -> Result<Vec<u8>, GitError> {
        self.check_config()?;
        self.start(args, env, None)
    }

    /// Refuses a repository whose config names a program.
    fn check_config(&self) -> Result<(), GitError> {
        program_setting(&self.start(LIST_ARGS, &[], None)?).map_or(Ok(()), |s| Err(s.into()))
    }

    /// Runs `git <args>` with extra environment variables and `input` as its
    /// standard input; returns raw stdout bytes.
    ///
    /// Repository config can name an external diff helper, which no `-c` value
    /// turns off: a command that prints a diff must pass `--no-ext-diff` and
    /// `--no-textconv`.
    fn start(
        &self,
        args: &[&str],
        env: &[(&str, &str)],
        input: Option<&str>,
    ) -> Result<Vec<u8>, GitError> {
        let output = self.output(args, env, input)?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(failure(args, &output))
        }
    }

    /// Whether the ignore rules git uses here leave out `path`, a file that
    /// may not exist yet.
    ///
    /// # Errors
    /// When git cannot tell.
    pub fn ignores(&self, path: &str) -> Result<bool, GitError> {
        self.check_config()?;
        let path = format!("{HERE}{path}");
        let args = ["check-ignore", "--quiet", "--", &path];
        let output = self.output(&args, &[], None)?;
        match output.status.code() {
            Some(EXIT_IGNORED) => Ok(true),
            Some(EXIT_NOT_IGNORED) => Ok(false),
            _ => Err(failure(&args, &output)),
        }
    }

    /// Which of `paths` [`Self::ignores`] says yes to.
    ///
    /// # Errors
    /// When git cannot tell.
    pub(crate) fn ignored_of(&self, paths: &[String]) -> Result<Vec<String>, GitError> {
        self.check_config()?;
        let paths: Vec<_> = paths.iter().map(|path| format!("{HERE}{path}")).collect();
        let input = paths.join("\0");
        let args = ["check-ignore", "-z", "--stdin"];
        let output = self.output(&args, &[], Some(&input))?;
        if !matches!(output.status.code(), Some(EXIT_IGNORED | EXIT_NOT_IGNORED)) {
            return Err(failure(&args, &output));
        }
        let listed = String::from_utf8_lossy(&output.stdout);
        let ignored = listed
            .split('\0')
            .filter_map(|path| path.strip_prefix(HERE));
        Ok(ignored.map(str::to_owned).collect())
    }

    /// Runs `git <args>` to its end, whatever its exit status.
    fn output(
        &self,
        args: &[&str],
        env: &[(&str, &str)],
        input: Option<&str>,
    ) -> Result<Output, GitError> {
        #[cfg(test)]
        trace::record(args);
        let mut command = computer::program(GIT_PROGRAM).map_err(|e| could_not_run(args, &e))?;
        command.args(["-c", NO_RECURSE]);
        command.args(self.location_args());
        command
            .args([
                NO_PAGER_FLAG,
                "-c",
                NO_HOOKS,
                "-c",
                NO_FSMONITOR,
                "-c",
                NO_PAGER_CONFIG,
                "-c",
                NO_PROTOCOL,
                "-c",
                NO_AUTO_GC,
                "-c",
                NO_AUTO_MAINTENANCE,
                "-c",
                NO_RERERE,
                "-c",
                NO_RELATIVE_PATHS,
                "-c",
                NO_SYMLINK_REFS,
            ])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            // `status` would lock the index to write file times in it, and a
            // checkpoint of the same worktree would find it taken.
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", NO_GLOBAL_CONFIG);
        if let Self::Worktree { index, .. } = self {
            command.envs(index.iter().map(|index| (INDEX_ENV, index)));
        }
        command.envs(env.iter().copied());
        run_in_time(&mut command, args, input)
    }

    /// Runs `git <args>` with extra environment variables; returns its
    /// trimmed stdout.
    pub fn run_with_env(&self, args: &[&str], env: &[(&str, &str)]) -> Result<String, GitError> {
        let stdout = self.execute(args, env)?;
        Ok(String::from_utf8_lossy(&stdout).trim().to_owned())
    }

    /// Runs `git <args>` and returns its raw, untrimmed stdout bytes (for `-z`
    /// NUL-delimited listings).
    pub fn run_raw_bytes(&self, args: &[&str]) -> Result<Vec<u8>, GitError> {
        self.execute(args, &[])
    }

    /// Runs `git <args>`; returns its raw stdout, and what it said on stderr
    /// without translating it.
    pub(crate) fn run_with_warnings(&self, args: &[&str]) -> Result<(Vec<u8>, String), GitError> {
        self.check_config()?;
        let output = self.output(args, &[("LC_ALL", "C")], None)?;
        if !output.status.success() {
            return Err(failure(args, &output));
        }
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        Ok((output.stdout, said))
    }

    /// Runs `git <args>`; returns its trimmed stdout.
    pub fn run(&self, args: &[&str]) -> Result<String, GitError> {
        self.run_with_env(args, &[])
    }

    /// Runs `git <args>` with `input` as its standard input; returns its
    /// trimmed stdout. For commands that read all of `input` before they
    /// print.
    pub fn run_with_input(&self, args: &[&str], input: &str) -> Result<String, GitError> {
        self.run_with_env_and_input(args, &[], input)
    }

    /// [`Self::run_with_input`] with extra environment variables.
    pub(crate) fn run_with_env_and_input(
        &self,
        args: &[&str],
        env: &[(&str, &str)],
        input: &str,
    ) -> Result<String, GitError> {
        self.check_config()?;
        let stdout = self.start(args, env, Some(input))?;
        Ok(String::from_utf8_lossy(&stdout).trim().to_owned())
    }

    fn location_args(&self) -> Vec<OsString> {
        match self {
            Self::In(dir) => vec!["-C".into(), dir.into()],
            Self::Worktree {
                git_dir, work_tree, ..
            } => {
                let mut git_dir_arg = OsString::from("--git-dir=");
                git_dir_arg.push(git_dir);
                let mut work_tree_arg = OsString::from("--work-tree=");
                work_tree_arg.push(work_tree);
                // `-C` too, so relative paths and pathspecs refer to the
                // worktree.
                vec!["-C".into(), work_tree.into(), git_dir_arg, work_tree_arg]
            }
        }
    }
}

/// Resolves the `(repo_root, common_dir)` of the non-bare Git repository
/// containing `path`.
///
/// Runs `git rev-parse --path-format=absolute --git-common-dir` and returns
/// `Ok(None)` when the common directory is not named `.git` (for example, a
/// bare repository). When `canonicalize` is `true`, both `common_dir` (before
/// checking `.git`) and `repo_root` are canonicalized with fallback to their
/// raw paths.
pub(crate) fn repo_root_and_common_dir(
    path: &Path,
    canonicalize: bool,
) -> Result<Option<(PathBuf, PathBuf)>, GitError> {
    let common =
        Git::in_dir(path).run(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    let common_path = PathBuf::from(common);
    let common_dir = if canonicalize {
        fs::canonicalize(&common_path).unwrap_or(common_path)
    } else {
        common_path
    };
    let Some(raw_root) = (match common_dir.file_name() {
        Some(name) if name == OsStr::new(DOT_GIT) => common_dir.parent().map(Path::to_path_buf),
        _ => None,
    }) else {
        return Ok(None);
    };
    let repo_root = if canonicalize {
        fs::canonicalize(&raw_root).unwrap_or(raw_root)
    } else {
        raw_root
    };
    Ok(Some((repo_root, common_dir)))
}

/// Runs `command`, a git with `args`, to its end, with `input` as its
/// standard input when given. One that does not end in time is stopped.
pub(crate) fn run_in_time(
    command: &mut Command,
    args: &[&str],
    input: Option<&str>,
) -> Result<Output, GitError> {
    git_run::run(command, input, limits())
        .map_err(|e| could_not_run(args, &e))?
        .map_err(|why| GitError::Late {
            command: args.first().copied().unwrap_or_default().to_owned(),
            why,
        })
}

fn could_not_run(args: &[&str], why: &io::Error) -> GitError {
    GitError::Failed {
        command: args.first().copied().unwrap_or_default().to_owned(),
        message: format!("could not run git: {why}"),
    }
}

/// What a git call that failed printed.
fn failure(args: &[&str], output: &Output) -> GitError {
    GitError::Failed {
        command: args.join(" "),
        message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    }
}

/// How long each call may take.
#[cfg(not(test))]
fn limits() -> git_run::Limits {
    git_run::LIMITS
}

#[cfg(test)]
pub(crate) mod trace {
    use std::cell::RefCell;

    thread_local! {
        static LOG: RefCell<Option<Vec<Vec<String>>>> = const { RefCell::new(None) };
    }

    pub(super) fn record(args: &[&str]) {
        LOG.with(|log| {
            if let Some(entries) = log.borrow_mut().as_mut() {
                entries.push(args.iter().map(|&arg| arg.to_owned()).collect());
            }
        });
    }

    /// Runs `run` while recording the git arguments of every `Git::output`
    /// invocation on the current thread.
    pub(crate) fn capture<T>(run: impl FnOnce() -> T) -> (T, Vec<Vec<String>>) {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                LOG.with(|log| *log.borrow_mut() = None);
            }
        }
        LOG.with(|log| *log.borrow_mut() = Some(Vec::new()));
        let _reset = Reset;
        let result = run();
        let calls = LOG.with(|log| log.borrow_mut().take().unwrap_or_default());
        (result, calls)
    }
}

#[cfg(test)]
use tests::limits;
#[cfg(test)]
#[path = "git_tests.rs"]
pub(crate) mod tests;
