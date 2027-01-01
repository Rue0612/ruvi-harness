//! Accepted code on an agent's branch (decision 0041).
//!
//! It gets there in commits of its own, made only by the daemon and marked
//! with a trailer, so a review can tell the agent's work from it. An agent
//! can't make one: it never writes to the repository.

use std::io;
use std::path::{Path, PathBuf};

use super::checkpoint::{NextIndex, alone};
use super::tree_draft::TreeDraft;
use super::{Identity, WorktreeError, WorktreeStore};
use crate::git::Git;

/// Message of the commits that bring accepted code to an agent.
const MESSAGE: &str = "Add code accepted from elsewhere\n\nRuvi-Harness-Accepted: yes";
/// Message of the commit an agent starts from when the user has files that are
/// not committed. They are the user's too, so it has the same trailer.
pub(super) const SAVED_MESSAGE: &str =
    "Start from the user's saved files\n\nRuvi-Harness-Accepted: yes";
/// Finds them by the trailer's line.
const GREP_TRAILER: &str = "--grep=^Ruvi-Harness-Accepted: yes$";
/// Start of the line of a commit's text that names one it was made on.
const PARENT_PREFIX: &str = "parent ";

/// Why accepted code waits.
const MOVED: &str = "the agent's branch moved meanwhile";

/// A commit with code that is the user's already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedCommit {
    /// Its id.
    pub id: String,
    /// The commit it was made on.
    pub parent: String,
}

impl WorktreeStore {
    /// The project's commit under `start`, when that holds the user's saved
    /// files.
    pub(super) fn under_saved(&self, start: &str) -> Result<Option<String>, WorktreeError> {
        // Its own text, which also tells of a parent that git was told to leave
        // out.
        let text = self.repo().run(&["cat-file", "commit", start])?;
        let (header, _) = text.split_once("\n\n").unwrap_or((&text, ""));
        let parent = header
            .lines()
            .find_map(|line| line.strip_prefix(PARENT_PREFIX));
        let saved = text.ends_with(SAVED_MESSAGE);
        Ok(parent.filter(|_| saved).map(str::to_owned))
    }

    /// The commit the worktree at `path` is on.
    ///
    /// # Errors
    /// When the worktree is gone or git fails.
    pub fn tip(&self, path: &Path) -> Result<String, WorktreeError> {
        Ok(self
            .git_at(path)?
            .run(&["rev-parse", "--verify", "HEAD^{commit}"])?)
    }

    pub(super) fn git_at(&self, path: &Path) -> Result<Git, WorktreeError> {
        self.git_of(&self.record_at(path)?, path)
    }

    fn record_at(&self, path: &Path) -> Result<PathBuf, WorktreeError> {
        self.record_of(path)
            .ok_or_else(|| WorktreeError::Gone(path.to_string_lossy().into_owned()))
    }

    /// Commits `draft`, which is `parent` with accepted code, on no branch.
    ///
    /// # Errors
    /// When git fails.
    pub fn commit_accepted(
        draft: &TreeDraft<'_>,
        parent: &str,
        identity: &Identity,
    ) -> Result<String, WorktreeError> {
        draft.commit(parent, MESSAGE, identity)
    }

    /// Moves `branch`, checked out at `path`, from `old` to `new` without
    /// touching a file: what the agent did not commit stays uncommitted.
    ///
    /// # Errors
    /// When the branch is not at `old` any more, a checkpoint takes too long, or
    /// git fails.
    pub fn advance(
        &self,
        path: &Path,
        branch: &str,
        (old, new): (&str, &str),
    ) -> Result<(), WorktreeError> {
        let record = self.record_at(path)?;
        let git = self.git_of(&record, path)?;
        let _only = alone(&record)?;
        let next = NextIndex::of(&record, path, old)?;
        let name = format!("refs/heads/{branch}");
        if git.run(&["rev-parse", "--verify", &name])? != old {
            return Err(io::Error::other(MOVED).into());
        }
        self.keep(branch, new)?;
        // With a path it leaves the branch, and it notes the times of the files.
        next.git.run(&["reset", "--quiet", new, "--", "."])?;
        next.put()?;
        git.run(&["update-ref", &name, new, old])?;
        Ok(())
    }

    /// The newest commit behind both `commit` and `tip`: `commit` itself
    /// when it is on the way to `tip`.
    ///
    /// # Errors
    /// When git fails, or they have nothing in common.
    pub fn on_the_way(&self, commit: &str, tip: &str) -> Result<String, WorktreeError> {
        let args = ["merge-base", "--end-of-options", commit, tip];
        Ok(self.repo().run(&args)?)
    }

    /// The commits with accepted code after `start`, up to `tip`, oldest
    /// first.
    ///
    /// # Errors
    /// When git fails.
    pub fn accepted_between(
        &self,
        start: &str,
        tip: &str,
    ) -> Result<Vec<AcceptedCommit>, WorktreeError> {
        let range = format!("{start}..{tip}");
        let list = self.repo().run(&[
            "rev-list",
            "--first-parent",
            "--reverse",
            "--parents",
            GREP_TRAILER,
            "--end-of-options",
            &range,
        ])?;
        let commits = list.lines().filter_map(|line| line.split_once(' '));
        Ok(commits
            .map(|(id, parent)| AcceptedCommit {
                id: id.to_owned(),
                parent: parent.to_owned(),
            })
            .collect())
    }

    /// Whether both commits have the same files.
    ///
    /// # Errors
    /// When git fails.
    pub fn same_files(&self, one: &str, other: &str) -> Result<bool, WorktreeError> {
        let tree = |commit: &str| {
            let tree = format!("{commit}^{{tree}}");
            self.repo()
                .run(&["rev-parse", "--verify", "--end-of-options", &tree])
        };
        Ok(tree(one)? == tree(other)?)
    }

    /// What changed from the commit `one` to `other`, as `git diff` shows it.
    ///
    /// # Errors
    /// When git fails.
    pub fn change_between(&self, one: &str, other: &str) -> Result<String, WorktreeError> {
        let plain = [
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
        ];
        let args = [&["diff"], &plain[..], &["--end-of-options", one, other]].concat();
        Ok(self.repo().run(&args)?)
    }

    /// Whether `branch` has work of its own that `known`, a commit, does not
    /// have. Accepted code is the user's already.
    ///
    /// # Errors
    /// When git fails.
    pub fn has_work_after(&self, known: &str, branch: &str) -> Result<bool, WorktreeError> {
        let range = format!("{known}..refs/heads/{branch}");
        let own = self.repo().run(&[
            "rev-list",
            "--count",
            "--invert-grep",
            GREP_TRAILER,
            "--end-of-options",
            &range,
        ])?;
        Ok(own != "0")
    }
}

#[cfg(test)]
#[path = "accepted_tests.rs"]
mod tests;
