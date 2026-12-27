//! Finished-worktree retention caps (Ruvi ADR 0008).
//!
//! What git says about a worktree that may go, and the removal. The daemon
//! picks which ones (`supervisor_worktree_cleanup`).

use super::locks::keep_unused;
use super::{AgentWorktree, DOT_GIT, WorktreeError, WorktreeStore};

/// Default maximum number of finished worktrees kept per repository before
/// the ones used longest ago go.
pub const DEFAULT_MAX_FINISHED_WORKTREES: usize = 8;

impl WorktreeStore {
    /// Returns `true` when `worktree` exists on disk and has uncommitted or
    /// untracked changes, or a repository inside it.
    pub fn is_dirty(&self, worktree: &AgentWorktree) -> Result<bool, WorktreeError> {
        if worktree.missing {
            return Ok(false);
        }
        let git = self.worktree_git(worktree)?;
        // The files of a repository inside the worktree are in no commit.
        let nested = super::changes::nested_repositories(&git)?
            .iter()
            .any(|path| worktree.path.join(path).join(DOT_GIT).exists());
        Ok(nested || super::changes::changes(&git, &worktree.path)?.dirty)
    }

    /// Returns `true` when `HEAD` in the main repository has all the work of
    /// `worktree.branch`. Accepted code brought there does not count.
    #[must_use]
    pub fn is_merged(&self, worktree: &AgentWorktree) -> bool {
        self.has_work_after("HEAD", &worktree.branch)
            .is_ok_and(|own| !own)
    }

    /// Whether `worktree` has files git ignores, which no commit keeps.
    pub fn has_ignored_files(&self, worktree: &AgentWorktree) -> Result<bool, WorktreeError> {
        let git = self.worktree_git(worktree)?;
        let ignored = ["--others", "--ignored", "--exclude-standard", "--directory"];
        Ok(!git.run(&[&["ls-files"], &ignored[..]].concat())?.is_empty())
    }

    /// Removes the directory of `worktree`, and its branch only when that has
    /// no work the project's `HEAD` lacks. Refuses one that is locked or has
    /// something in no commit.
    pub fn clean(&self, worktree: &AgentWorktree) -> Result<(), WorktreeError> {
        if self.is_merged(worktree) {
            return self.remove(&worktree.id, false).map(drop);
        }
        let _unused = keep_unused(worktree)?;
        if self.is_dirty(worktree)? {
            return Err(WorktreeError::Dirty(worktree.id.clone()));
        }
        // Once `--force` skips the sandbox's own files; a lock needs it twice.
        let path = worktree.path.to_string_lossy();
        self.repo()
            .run(&["worktree", "remove", "--force", "--", &path])?;
        Ok(())
    }
}
