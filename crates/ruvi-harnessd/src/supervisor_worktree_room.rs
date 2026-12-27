//! Room on the disk for one more worktree, below `max_disk_bytes` (decision
//! `0071`).

use crate::supervisor::{RpcError, Supervisor};
use crate::worktrees::WorktreeStore;

impl Supervisor {
    /// Makes room for one more worktree. Above the limit, the finished ones
    /// of `store` go first, the one used longest ago before the others.
    ///
    /// # Errors
    /// When that is not enough. Nothing else is ever removed.
    pub(crate) fn make_room(&self, store: &WorktreeStore) -> Result<(), RpcError> {
        let Err(mut full) = self.check_disk() else {
            return Ok(());
        };
        for id in self.finished_worktrees(store) {
            if !self.clean_worktree(store, &id) {
                continue;
            }
            self.clean_builds(store);
            match self.check_disk() {
                Ok(()) => return Ok(()),
                Err(err) => full = err,
            }
        }
        Err(full)
    }
}
