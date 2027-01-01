//! The worktree of an agent that only reads: before each answer it gets the
//! user's files as they are now (decision `0110`).

use super::changes::changes;
use super::checkpoint::alone;
use super::include::copy_worktree_includes;
use super::{AgentWorktree, WorktreeError, WorktreeStore};

impl WorktreeStore {
    /// Puts `worktree` and its branch at `commit`, and every tracked file
    /// with them. The ignored files to copy are the user's as they are now, and
    /// no other file stays. What anybody changed there is lost, so it is only for an
    /// agent that can change nothing.
    ///
    /// # Errors
    /// When the worktree is gone, a checkpoint takes too long, or git fails.
    pub fn put_at(&self, worktree: &AgentWorktree, commit: &str) -> Result<(), WorktreeError> {
        let git = self.worktree_git(worktree)?;
        let _only = alone(&self.git_dir_of(worktree)?)?;
        // Only the user's files are in there, and some may be gone by now.
        git.run(&["clean", "--quiet", "-x", "-d", "--force", "--force"])?;
        copy_worktree_includes(&self.repo_root, &worktree.path, &self.project())?;
        let there = self.tip(&worktree.path)?;
        let same = self.same_files(&there, commit).unwrap_or(false);
        if same && !changes(&git, &worktree.path, &self.private()?)?.dirty {
            return Ok(());
        }
        let commit = if same {
            &there
        } else {
            self.copy_start(&worktree.id, commit)?;
            commit
        };
        git.run(&["reset", "--quiet", "--hard", commit])?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "renew_tests.rs"]
mod tests;
