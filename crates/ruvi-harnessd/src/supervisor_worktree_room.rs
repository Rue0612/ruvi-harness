//! Room on the disk for one more worktree, below `max_disk_bytes` (decision
//! `0071`).

use crate::quotas::QuotaError;
use crate::supervisor::{RpcError, Supervisor, map_quota_error};
use crate::worktrees::WorktreeStore;

impl Supervisor {
    /// Makes room for one more worktree. Above the limit, the finished ones
    /// of `store` go first, the one used longest ago before the others.
    ///
    /// # Errors
    /// When that is not enough. Nothing else is ever removed.
    pub(crate) fn make_room(&self, store: &WorktreeStore) -> Result<(), RpcError> {
        let mut full = match self.check_disk() {
            Err(full @ QuotaError::DiskBudgetExceeded { .. }) => full,
            // When nobody knows how much is used, nothing is removed for it.
            other => return other.map_err(map_quota_error),
        };
        for id in self.finished_worktrees(store) {
            if !self.clean_worktree(store, &id) {
                continue;
            }
            self.clean_builds(store);
            match self.check_disk() {
                Ok(()) => return Ok(()),
                Err(err @ QuotaError::DiskBudgetExceeded { .. }) => full = err,
                Err(err) => return Err(map_quota_error(err)),
            }
        }
        Err(map_quota_error(full))
    }
}
