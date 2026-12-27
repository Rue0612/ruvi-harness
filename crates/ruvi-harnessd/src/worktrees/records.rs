//! Git's records of the worktrees. Git makes one in steps, and until the last
//! it looks like that of a worktree that is gone: a prune at that moment
//! removes it, and the new worktree fails.

use std::sync::{PoisonError, RwLock};

use super::{WorktreeError, WorktreeStore};

/// Read while a worktree is made, written to prune.
static RECORDS: RwLock<()> = RwLock::new(());

impl WorktreeStore {
    /// Runs `git worktree add` with `args`, without the records of worktrees
    /// that are gone: one at the same path or on the same branch refuses it.
    pub(super) fn add_worktree(&self, args: &[&str]) -> Result<(), WorktreeError> {
        self.prune_records()?;
        let _making = RECORDS.read().unwrap_or_else(PoisonError::into_inner);
        let add = ["worktree", "add", "--quiet"];
        self.repo().run(&[&add, args].concat())?;
        Ok(())
    }

    /// Removes the records of worktrees that are gone, while none is made.
    pub(crate) fn prune_records(&self) -> Result<(), WorktreeError> {
        let _pruning = RECORDS.write().unwrap_or_else(PoisonError::into_inner);
        self.repo().run(&["worktree", "prune"])?;
        Ok(())
    }
}
