//! Room on the disk for one more worktree, below `max_disk_bytes` (decision
//! `0071`).

use crate::disk_accounting::EvictionAccounting;
use crate::quotas::QuotaError;
use crate::supervisor::{RpcError, Supervisor, map_quota_error};
use crate::supervisor_proofs::PROOFS_DIR;
use crate::worktrees::WorktreeStore;

impl Supervisor {
    /// Makes room for one more worktree. Above the limit, the finished ones
    /// of `store` go first, the one used longest ago before the others.
    ///
    /// # Errors
    /// When that is not enough. Nothing else is ever removed.
    pub(crate) fn make_room(&self, store: &WorktreeStore) -> Result<(), RpcError> {
        let (full, elsewhere_bytes, limit_bytes, initial) = match self.check_disk_breakdown() {
            Ok(()) => return Ok(()),
            // Others alone are above it, so nothing here would help.
            Err((
                full @ QuotaError::DiskBudgetExceeded {
                    elsewhere_bytes,
                    limit_bytes,
                    ..
                },
                measured,
            )) if elsewhere_bytes < limit_bytes => (full, elsewhere_bytes, limit_bytes, measured),
            // Or nobody knows how much is used.
            Err((other, _)) => return Err(map_quota_error(other)),
        };

        let mut accounting = EvictionAccounting::new(&initial.breakdown);
        let agents_dir = self.agents_dir(store);
        let mut evicted = false;

        for id in self.finished_worktrees(store) {
            if !self.clean_worktree(store, &id) {
                continue;
            }
            evicted = true;
            accounting.remove_bucket(&store.base().join(&id));
            self.clean_builds(store);
            let proofs_dir = agents_dir.join(&id).join(PROOFS_DIR);
            if std::fs::symlink_metadata(&proofs_dir).is_err() {
                accounting.remove_bucket(&proofs_dir);
            }
            for bucket in accounting.buckets_under(&agents_dir) {
                if std::fs::symlink_metadata(&bucket).is_err() {
                    accounting.remove_bucket(&bucket);
                }
            }
            if accounting
                .estimated_own_bytes()
                .saturating_add(elsewhere_bytes)
                < limit_bytes
            {
                break;
            }
        }

        if !evicted {
            return Err(map_quota_error(full));
        }

        let mut final_own = accounting.estimated_own_bytes();
        let margin = accounting.shared_margin();
        let estimated_used = final_own.saturating_add(elsewhere_bytes);
        if margin > 0 && estimated_used.abs_diff(limit_bytes) <= margin {
            final_own = self
                .measure_disk_after(initial.generation)
                .breakdown
                .total_bytes;
        }
        self.quotas.check_disk(final_own).map_err(map_quota_error)
    }
}

#[cfg(all(test, unix))]
#[path = "supervisor_worktree_room_tests.rs"]
mod tests;
