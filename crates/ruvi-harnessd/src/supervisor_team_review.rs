//! The test that judged a task, in the review of its work (decision `0047`).
//!
//! It is added to the commits the review compares, which are on no branch:
//! the agent that did the work has an empty file there, also when it opens
//! again.

use collective::plan::JudgingTest;

use crate::chats::ChatKey;
use crate::git_reader::ObjectId;
use crate::supervisor::{REVIEW_ERROR, RpcError, Supervisor, WORKTREE_ERROR, err_code};
use crate::worktrees::{ReviewRange, WorktreeStore};

/// What a review compares.
pub(crate) struct ReviewEnds {
    /// Where it starts, with the accepted code the agent got on the way.
    pub base: ObjectId,
    /// Where it ends.
    pub head: ObjectId,
    /// The test that judged the work, which `head` has.
    pub judged_by: Option<JudgingTest>,
}

impl Supervisor {
    /// The commits to review of the work of agent `id` in `range`, from
    /// `since` or else from where the user got to.
    pub(crate) fn review_ends(
        &self,
        store: &WorktreeStore,
        id: &str,
        range: &ReviewRange,
        since: Option<ObjectId>,
    ) -> Result<ReviewEnds, RpcError> {
        let judged_by = self.goals.judged_by(store.repo_root(), id);
        let seen = judged_by.as_ref().is_some_and(|test| match &since {
            Some(since) => has_test(store, since.as_str(), test),
            None => self.saw_test(store, id),
        });
        let start = match since {
            Some(since) => since,
            None => self.review_base(store, id, range)?,
        };
        let mut base = self.with_accepted(store, start.as_str(), &range.tip)?;
        let mut head = ObjectId::parse(&range.tip).map_err(err_code(REVIEW_ERROR))?;
        if let Some(test) = &judged_by {
            head = self.with_test(store, head.as_str(), test)?;
            if seen {
                base = self.with_test(store, base.as_str(), test)?;
            }
        }
        Ok(ReviewEnds {
            base,
            head,
            judged_by,
        })
    }

    /// How far the user is done, `done`, with the test that judged the work
    /// of agent `id` when they are done with that too.
    pub(crate) fn done_with_test(
        &self,
        store: &WorktreeStore,
        id: &str,
        done: ObjectId,
    ) -> Result<ObjectId, RpcError> {
        match self.goals.judged_by(store.repo_root(), id) {
            Some(test) if self.saw_test(store, id) => self.with_test(store, done.as_str(), &test),
            _ => Ok(done),
        }
    }

    /// Whether a review of agent `id` that ends at `head` shows the test.
    pub(crate) fn shows_test(&self, store: &WorktreeStore, id: &str, head: &str) -> bool {
        let test = self.goals.judged_by(store.repo_root(), id);
        test.is_some_and(|test| has_test(store, head, &test))
    }

    /// Whether the user is done with a review of agent `id` that had the test.
    fn saw_test(&self, store: &WorktreeStore, id: &str) -> bool {
        ChatKey::new(store.repo_root(), id)
            .and_then(|key| self.chats.load(&key))
            .is_ok_and(|chat| chat.reviewed_test)
    }

    /// `commit` with the code of `test`, on no branch.
    fn with_test(
        &self,
        store: &WorktreeStore,
        commit: &str,
        test: &JudgingTest,
    ) -> Result<ObjectId, RpcError> {
        let file = (test.file.path(), test.code.as_str());
        let index = self.free_index(store);
        let made = store
            .with_test(index, commit, file, &self.config.identity())
            .map_err(err_code(WORKTREE_ERROR))?;
        ObjectId::parse(&made).map_err(err_code(REVIEW_ERROR))
    }
}

fn has_test(store: &WorktreeStore, commit: &str, test: &JudgingTest) -> bool {
    store.has_text(commit, test.file.path(), &test.code)
}
