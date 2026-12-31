//! The commits a review of an agent's work compares.

use super::{BRANCH_PREFIX, WorktreeError, WorktreeSnapshot, WorktreeStore};

/// The two commits of a review, as full object ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewRange {
    /// Where the agent's work starts: the commit its branch was made at, or a
    /// later one that the project's `HEAD` has too, after somebody merged by hand.
    pub fork: String,
    /// The tip of the agent's branch.
    pub tip: String,
}

impl WorktreeStore {
    /// The commit the main worktree is at.
    ///
    /// # Errors
    /// When git fails.
    pub fn head(&self) -> Result<String, WorktreeError> {
        let head = ["rev-parse", "--verify", "HEAD^{commit}"];
        Ok(self.project().run(&head)?)
    }

    /// Whether `older` is `newer` or one of the commits behind it.
    #[must_use]
    pub fn is_ancestor(&self, older: &str, newer: &str) -> bool {
        let ask = ["merge-base", "--is-ancestor", older, newer];
        self.repo().run(&ask).is_ok()
    }

    /// The start and tip of the branch of agent `id`, read from the
    /// repository's refs (never from the agent's worktree).
    pub fn review_range(&self, id: &str) -> Result<ReviewRange, WorktreeError> {
        let worktree = self.get(id)?;
        let branch = format!("refs/heads/{BRANCH_PREFIX}{}^{{commit}}", worktree.id);
        let repo = self.repo();
        let tip = repo.run(&["rev-parse", "--verify", "--end-of-options", &branch])?;
        let start = self.start_of(&worktree.id)?;
        let head = (tip != start).then(|| self.head().ok()).flatten();
        Ok(self.review_range_from(start, tip, head.as_deref()))
    }

    /// Like [`Self::review_range`], using pre-fetched refs and `HEAD` from
    /// `snapshot`.
    pub(crate) fn review_range_in(
        &self,
        snapshot: &WorktreeSnapshot,
        id: &str,
    ) -> Result<ReviewRange, WorktreeError> {
        let tip = snapshot
            .tips
            .get(id)
            .ok_or_else(|| WorktreeError::NotFound(id.to_owned()))?
            .clone();
        let start = snapshot
            .starts
            .get(id)
            .ok_or_else(|| WorktreeError::NotFound(id.to_owned()))?
            .clone();
        Ok(self.review_range_from(start, tip, snapshot.head.as_deref()))
    }

    /// Resolves `ReviewRange` from pre-resolved `start`, `tip`, and main
    /// `head`, short-circuiting empty ranges (`tip == start`).
    fn review_range_from(&self, start: String, tip: String, head: Option<&str>) -> ReviewRange {
        if tip == start {
            return ReviewRange { fork: start, tip };
        }
        let shared = head
            .and_then(|head| self.on_the_way(head, &tip).ok())
            .filter(|at| self.is_ancestor(&start, at));
        let fork = shared.unwrap_or(start);
        ReviewRange { fork, tip }
    }

    /// Whether `commit` is on the way from the start to the tip of
    /// `range`, both included.
    #[must_use]
    pub fn is_in_range(&self, commit: &str, range: &ReviewRange) -> bool {
        if range.fork == range.tip {
            return commit == range.tip;
        }
        let after_fork = commit == range.fork || self.is_ancestor(&range.fork, commit);
        after_fork && (commit == range.tip || self.is_ancestor(commit, &range.tip))
    }
}
