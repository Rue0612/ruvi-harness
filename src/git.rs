//! Running `git` safely from the plugin.
//!
//! Every call disables repository hooks and `core.fsmonitor`, reads no global
//! config, never prompts,
//! and returns git's trimmed stdout or a [`GitError`] with its stderr. Calls
//! that touch an agent's worktree name its git directory and work tree
//! explicitly (see [`Git::in_worktree`]): the `.git` file inside a worktree is
//! written by the agent, so it is never trusted to say where the repository
//! is.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

/// `core.hooksPath` while the plugin runs git: repository hooks never run.
const NO_HOOKS: &str = "core.hooksPath=/dev/null";
/// `core.fsmonitor` while the plugin runs git: a file system monitor program
/// set in the repository's config never runs.
const NO_FSMONITOR: &str = "core.fsmonitor=false";
/// `GIT_CONFIG_GLOBAL` for every git the harness starts: no global config.
/// In the plugin sandbox the home directory cannot be read, and git stops on
/// an unreadable `~/.gitconfig`; outside it, the result is the same, so a
/// user's global settings never change what the harness does.
pub const NO_GLOBAL_CONFIG: &str = "/dev/null";
/// The git program, looked up in `$PATH`.
const GIT_PROGRAM: &str = "git";

/// A failed git call.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("git {command}: {message}")]
pub struct GitError {
    /// The git arguments that failed.
    pub command: String,
    /// What git printed on stderr, or why it could not run.
    pub message: String,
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
        }
    }

    /// Runs `git <args>` with extra environment variables; returns its
    /// trimmed stdout.
    pub fn run_with_env(&self, args: &[&str], env: &[(&str, &str)]) -> Result<String, GitError> {
        let mut command = Command::new(GIT_PROGRAM);
        command.args(self.location_args());
        command
            .args(["-c", NO_HOOKS, "-c", NO_FSMONITOR])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_GLOBAL", NO_GLOBAL_CONFIG)
            .envs(env.iter().copied());
        let output = command.output().map_err(|e| GitError {
            command: args.first().copied().unwrap_or_default().to_owned(),
            message: format!("could not run git: {e}"),
        })?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
        } else {
            Err(GitError {
                command: args.join(" "),
                message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            })
        }
    }

    /// Runs `git <args>`; returns its trimmed stdout.
    pub fn run(&self, args: &[&str]) -> Result<String, GitError> {
        self.run_with_env(args, &[])
    }

    fn location_args(&self) -> Vec<OsString> {
        match self {
            Self::In(dir) => vec!["-C".into(), dir.into()],
            Self::Worktree { git_dir, work_tree } => {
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
