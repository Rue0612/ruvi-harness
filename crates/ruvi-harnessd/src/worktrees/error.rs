//! What can go wrong with an agent's worktree.

use std::io;
use std::path::PathBuf;

use super::{BRANCH_PREFIX, MAX_AGENT_NAME_LEN, locks};
use crate::git::GitError;

/// Why a worktree operation failed.
#[derive(Debug, thiserror::Error)]
pub enum WorktreeError {
    /// The project is not inside a git repository.
    #[error("not a git repository: {0}")]
    NotARepo(PathBuf),
    /// The project's Git data is not in a `.git` directory of its own.
    #[error(
        "agents don't work in `{}`: its Git data is not in a `.git` folder of its own, as in a submodule or a bare repository",
        .0.display()
    )]
    NoProject(PathBuf),
    /// The agent name is empty, too long or has characters other than
    /// `a-z`, `0-9` and `-`.
    #[error(
        "invalid agent name `{0}`: use 1 to {MAX_AGENT_NAME_LEN} of a-z, 0-9 and -, starting with a letter or digit"
    )]
    InvalidName(String),
    /// No agent worktree has this id.
    #[error("no agent worktree `{0}`")]
    NotFound(String),
    /// The worktree directory is gone; only its branch is left.
    #[error("the worktree of agent `{0}` is gone (only its branch is left)")]
    Gone(String),
    /// The worktree is under another data directory. It may be there or not,
    /// and is never touched.
    #[error("agent `{id}` is not kept here: its files are in `{}`", path.display())]
    Elsewhere {
        /// Worktree identifier.
        id: String,
        /// Where Git says it is.
        path: PathBuf,
    },
    /// The agent is from before the harness had a repository of its own, and
    /// only its branch is left, in the project. It is never touched.
    #[error(
        "agent `{0}` is from before: its work is on the branch `{BRANCH_PREFIX}{0}` of the project"
    )]
    Before(String),
    /// Agents can't work in this project.
    #[error("agents don't work in `{}`: {why}", project.display())]
    Unsupported {
        /// The project.
        project: PathBuf,
        /// What stops them.
        why: &'static str,
    },
    /// In a sandbox of Ruvi's, the ignore rules from outside the project can't
    /// be read.
    #[error(
        "your files were not copied, because Git's ignore rules from outside the project can't be read here: {}",
        .0.as_ref().map_or("Ruvi named no file in RUVI_SERVICE_IGNORE".into(), |file| file.display().to_string())
    )]
    NoIgnoreRules(Option<PathBuf>),
    /// The worktree has uncommitted or untracked changes.
    #[error(
        "agent `{0}` has uncommitted changes (use `:harness checkpoint {0}` to keep them or `:harness discard {0}` to throw them away)"
    )]
    Dirty(String),
    /// The agent branch has commits that the current branch does not have.
    #[error(
        "agent `{0}` has commits that are not merged (use `:harness discard {0}` to throw them away)"
    )]
    Unmerged(String),
    /// The worktree is locked by a running agent or by the user.
    #[error("agent `{id}` worktree is locked{}", locks::describe(.id, .reason))]
    Locked {
        /// Worktree identifier.
        id: String,
        /// Lock reason reported by Git.
        reason: String,
    },
    /// Its directory can't be locked, so nobody knows whether it is in use.
    #[error("cannot tell whether an agent works in `{id}`, so it stays as it is: {source}")]
    NoLocks {
        /// Worktree identifier.
        id: String,
        /// Why.
        source: io::Error,
    },
    /// `git` failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// A filesystem operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
}
