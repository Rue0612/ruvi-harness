//! Finished-worktree retention caps (Ruvi ADR 0008).
//!
//! What git says about a worktree that may go, and the removal. The daemon
//! picks which ones (`supervisor_worktree_cleanup`).

use super::changes::{changes, has_nested_files};
use super::closed::run_reading_all;
use super::locks::keep_unused;
use super::{AgentWorktree, WorktreeError, WorktreeStore};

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
        Ok(has_nested_files(&git, &worktree.path)?
            || changes(&git, &worktree.path, &self.private()?)?.dirty)
    }

    /// Returns `true` when `worktree.branch` has no work of its own, or the
    /// project's `HEAD` has it all. Accepted code brought there does not count.
    #[must_use]
    pub fn is_merged(&self, worktree: &AgentWorktree) -> bool {
        self.review_range(&worktree.id)
            .and_then(|range| self.has_work_after(&range.fork, &worktree.branch))
            .is_ok_and(|own| !own)
    }

    /// Whether `worktree` has files git ignores, which no commit keeps.
    pub fn has_ignored_files(&self, worktree: &AgentWorktree) -> Result<bool, WorktreeError> {
        let git = self.worktree_git(worktree)?;
        let ignored = ["--others", "--ignored", "--exclude-standard", "--directory"];
        let args = [&["ls-files"], &ignored[..]].concat();
        Ok(!run_reading_all(&git, &worktree.path, &args)?.is_empty())
    }

    /// Removes the directory of `worktree`, and its branch only when that has
    /// no work that the project lacks. Refuses one that is locked or has
    /// something in no commit.
    pub fn clean(&self, worktree: &AgentWorktree) -> Result<(), WorktreeError> {
        if self.is_merged(worktree) {
            let removed = self.remove(&worktree.id, false)?;
            if let Some(err) = removed.branch_kept {
                eprintln!("ruvi-harnessd: branch `{}` stays: {err}", worktree.branch);
            }
            return Ok(());
        }
        let _unused = keep_unused(worktree)?;
        if self.is_dirty(worktree)? {
            return Err(WorktreeError::Dirty(worktree.id.clone()));
        }
        if !worktree.missing {
            // It can be one made by hand, and the branch is all that stays.
            self.keep(&worktree.branch, &self.tip(&worktree.path)?)?;
        }
        self.take_away(worktree)
    }
}
