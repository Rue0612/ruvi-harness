//! The commits a review of an agent's work compares.

use super::{BRANCH_PREFIX, WorktreeError, WorktreeStore};

/// The two commits of a review, as full object ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewRange {
    /// Where the agent's work starts: the fork point of its branch and the
    /// main worktree's `HEAD`.
    pub fork: String,
    /// The tip of the agent's branch.
    pub tip: String,
}

impl WorktreeStore {
    /// The fork point and tip of the branch of agent `id`, read from the
    /// repository's refs (never from the agent's worktree).
    pub fn review_range(&self, id: &str) -> Result<ReviewRange, WorktreeError> {
        let worktree = self.get(id)?;
        let branch = format!("refs/heads/{BRANCH_PREFIX}{}^{{commit}}", worktree.id);
        let repo = self.repo();
        let tip = repo.run(&["rev-parse", "--verify", "--end-of-options", &branch])?;
        let fork = repo.run(&["merge-base", "--end-of-options", "HEAD", &tip])?;
        Ok(ReviewRange { fork, tip })
    }
}
