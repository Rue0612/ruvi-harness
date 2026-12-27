//! Removing the worktree of an agent.

use super::{AgentWorktree, WorktreeError, WorktreeStore, leftovers, locks};
use crate::git::GitError;

/// What [`WorktreeStore::remove`] did.
#[derive(Debug)]
pub struct Removed {
    /// The worktree that was removed.
    pub worktree: AgentWorktree,
    /// Why the branch could not be deleted, when it was kept. Ruvi's sandbox
    /// lets the harness create branches but not delete them
    /// (`.git/packed-refs` and `.git/config` stay read-only), so the user
    /// deletes it.
    pub branch_kept: Option<GitError>,
}

impl WorktreeStore {
    /// Removes the worktree `id`, then tries to delete its branch. Refuses if
    /// locked. Unless `discard` is set, also refuses when the worktree has
    /// uncommitted changes or the branch has commits the main worktree's `HEAD`
    /// does not have, so no work is lost.
    pub fn remove(&self, id: &str, discard: bool) -> Result<Removed, WorktreeError> {
        let entry = self.get(id)?;
        if let Some(reason) = entry.locked_reason {
            return Err(WorktreeError::Locked {
                id: id.to_owned(),
                reason,
            });
        }
        let unused = locks::keep_unused(&entry)?;
        if !discard {
            if self.is_dirty(&entry)? {
                return Err(WorktreeError::Dirty(id.to_owned()));
            }
            if !self.is_merged(&entry) {
                return Err(WorktreeError::Unmerged(id.to_owned()));
            }
        }
        if entry.missing {
            // Its record would keep the branch.
            self.forget(&entry.path)?;
        } else {
            self.take_away(&entry)?;
        }
        drop(unused);
        // Nothing uses the branch now: a lock on it is of a git that is gone.
        leftovers::clear_branch(&self.common_dir, &entry.branch)?;
        let branch_kept = self
            .repo()
            .run(&["branch", "-D", "--", &entry.branch])
            .err();
        Ok(Removed {
            worktree: entry,
            branch_kept,
        })
    }
}
