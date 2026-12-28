//! Running per-worktree disk accounting during single-pass worktree eviction.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::disk_scan::DiskBreakdown;

/// Running disk accounting during single-pass worktree eviction.
#[derive(Clone, Debug)]
pub(crate) struct EvictionAccounting {
    estimated_own: u64,
    bucket_bytes: BTreeMap<PathBuf, u64>,
    cross_shared: Vec<SharedGroupState>,
}

#[derive(Clone, Debug)]
struct SharedGroupState {
    bytes: u64,
    outside: bool,
    remaining_buckets: Vec<PathBuf>,
    had_removed_bucket: bool,
}

impl EvictionAccounting {
    /// Starts accounting from a single-pass [`DiskBreakdown`].
    #[must_use]
    pub(crate) fn new(breakdown: &DiskBreakdown) -> Self {
        let cross_shared = breakdown
            .cross_shared
            .iter()
            .map(|group| SharedGroupState {
                bytes: group.bytes,
                outside: group.outside,
                remaining_buckets: group.buckets.clone(),
                had_removed_bucket: false,
            })
            .collect();
        Self {
            estimated_own: breakdown.total_bytes,
            bucket_bytes: breakdown.bucket_bytes.clone(),
            cross_shared,
        }
    }

    /// Subtracts the bytes of a removed tracked directory bucket. Calling this
    /// twice for the same path is a no-op.
    pub(crate) fn remove_bucket(&mut self, path: &Path) {
        if let Some(sole) = self.bucket_bytes.remove(path) {
            self.estimated_own = self.estimated_own.saturating_sub(sole);
        }
        for group in &mut self.cross_shared {
            let before = group.remaining_buckets.len();
            group.remaining_buckets.retain(|p| p != path);
            if group.remaining_buckets.len() < before {
                group.had_removed_bucket = true;
                if !group.outside && group.remaining_buckets.is_empty() {
                    self.estimated_own = self.estimated_own.saturating_sub(group.bytes);
                }
            }
        }
    }

    /// Estimated remaining `own_bytes` after all recorded removals.
    #[must_use]
    pub(crate) const fn estimated_own_bytes(&self) -> u64 {
        self.estimated_own
    }

    /// Total bytes of hard-linked files shared between at least one removed
    /// directory and at least one remaining directory.
    #[must_use]
    pub(crate) fn shared_margin(&self) -> u64 {
        self.cross_shared
            .iter()
            .filter(|g| g.had_removed_bucket && (g.outside || !g.remaining_buckets.is_empty()))
            .fold(0_u64, |acc, g| acc.saturating_add(g.bytes))
    }

    /// Tracked bucket paths currently remaining under `parent`.
    #[must_use]
    pub(crate) fn buckets_under(&self, parent: &Path) -> Vec<PathBuf> {
        self.bucket_bytes
            .keys()
            .filter(|path| path.starts_with(parent))
            .cloned()
            .collect()
    }
}
