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
            // Others alone are above it, so nothing here would help.
            Err(
                full @ QuotaError::DiskBudgetExceeded {
                    elsewhere_bytes,
                    limit_bytes,
                    ..
                },
            ) if elsewhere_bytes < limit_bytes => full,
            // Or nobody knows how much is used.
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
