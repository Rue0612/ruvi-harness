//! Finished-worktree retention caps (Ruvi ADR 0008).
//!
//! Keeps disk usage bounded by pruning the oldest clean, merged, unlocked
//! worktrees above [`RetentionPolicy::max_finished_worktrees`], while never
//! deleting dirty, unmerged, or locked worktrees.

use std::path::Path;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::{AgentWorktree, DOT_GIT, Removed, WorktreeError, WorktreeStore};

/// Default maximum number of finished (clean, merged, unlocked) worktrees kept
/// per repository before pruning oldest entries.
pub const DEFAULT_MAX_FINISHED_WORKTREES: usize = 8;

/// Policy controlling how many finished worktrees are retained per repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RetentionPolicy {
    /// Maximum clean, merged, unlocked worktrees to retain (`0` removes all
    /// finished worktrees immediately).
    pub max_finished_worktrees: usize,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            max_finished_worktrees: DEFAULT_MAX_FINISHED_WORKTREES,
        }
    }
}

fn path_mtime_or_epoch(path: &Path) -> SystemTime {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

impl WorktreeStore {
    /// Copies `.worktreeinclude` matches from the main repository checkout into
    /// `worktree_path`.
    pub fn apply_worktree_includes(
        &self,
        worktree_path: &Path,
    ) -> Result<super::IncludeReport, WorktreeError> {
        super::include::copy_worktree_includes(&self.repo_root, worktree_path, &self.repo())
    }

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

    /// Returns `true` when `worktree.branch` is an ancestor of `HEAD` in the
    /// main repository (all commits already integrated).
    #[must_use]
    pub fn is_merged(&self, worktree: &AgentWorktree) -> bool {
        self.repo()
            .run(&["merge-base", "--is-ancestor", &worktree.branch, "HEAD"])
            .is_ok()
    }

    /// Removes the oldest finished (unlocked, clean, and merged into `HEAD`)
    /// worktrees exceeding `policy.max_finished_worktrees`. Dirty, unmerged, and
    /// locked worktrees are always preserved.
    pub fn prune_finished(&self, policy: RetentionPolicy) -> Result<Vec<Removed>, WorktreeError> {
        let mut eligible = Vec::new();
        for wt in self.list()? {
            if wt.locked_reason.is_some() || self.is_dirty(&wt)? || !self.is_merged(&wt) {
                continue;
            }
            eligible.push((path_mtime_or_epoch(&wt.path), wt));
        }

        let excess = eligible.len().saturating_sub(policy.max_finished_worktrees);
        if excess == 0 {
            return Ok(Vec::new());
        }

        eligible.sort_by(|(a_time, a_wt), (b_time, b_wt)| {
            a_time.cmp(b_time).then_with(|| a_wt.id.cmp(&b_wt.id))
        });

        let mut removed = Vec::with_capacity(excess);
        for (_, wt) in eligible.into_iter().take(excess) {
            removed.push(self.remove(&wt.id, false)?);
        }
        Ok(removed)
    }
}
