//! What the proofs of a review run on: the user's files as they are now with
//! the agent's work joined in (`docs/collective-design.md` §8, decision
//! 0029).

use crate::join::{JoinOutcome, describe_hold_reason};
use crate::supervisor::{RpcError, Supervisor, WORKTREE_ERROR, err_code};
use crate::supervisor_join::{JoinSpec, Joiner};
use crate::worktrees::photo::{OpenText, Photo, global_ignore_rules};
use crate::worktrees::tree_draft::TreeDraft;
use crate::worktrees::{WorktreeError, WorktreeStore};

/// Why a link or a submodule that both sides changed isn't joined.
const NOT_A_FILE: &str = "a link or a submodule changed on both sides";

/// The agent's commits a review is about.
pub(crate) struct Work<'a> {
    /// How far the user is done with the agent's work.
    pub done: &'a str,
    /// Where the review starts: after `done` when an earlier one still waits.
    pub base: &'a str,
    /// Where it ends.
    pub head: &'a str,
}

/// The two versions the proofs compare, as commits of the copy.
pub(crate) struct Joined {
    /// The user's files, with the agent's work that waits in earlier
    /// reviews.
    pub before: String,
    /// The same with the work of this review.
    pub after: String,
}

/// A path that could not be joined, and why.
pub(crate) type Held = (String, String);

impl Supervisor {
    /// Copies the user's files into `photo`, with `open` in place of what is
    /// on disk, and joins `work` to them. When a file can't be joined there
    /// is nothing whole to test: answers those files instead.
    pub(crate) fn join_with_files(
        &self,
        photo: &Photo<'_>,
        joiner: &mut Joiner,
        open: &[OpenText],
        work: &Work<'_>,
    ) -> Result<Result<Joined, Vec<Held>>, RpcError> {
        let ignored = global_ignore_rules().map_err(err_code(WORKTREE_ERROR))?;
        let files = photo
            .take(open, &ignored, &self.config.identity())
            .map_err(err_code(WORKTREE_ERROR))?;
        let before = if work.done == work.base {
            files.clone()
        } else {
            match self.join_commits(photo, joiner, &files, (work.done, work.base))? {
                Ok(before) => before,
                Err(held) => return Ok(Err(held)),
            }
        };
        let after = self.join_commits(photo, joiner, &files, (work.done, work.head))?;
        Ok(after.map(|after| Joined { before, after }))
    }

    /// Joins the agent's commits from `base` to `other` to `current`.
    fn join_commits(
        &self,
        photo: &Photo<'_>,
        joiner: &mut Joiner,
        current: &str,
        (base, other): (&str, &str),
    ) -> Result<Result<String, Vec<Held>>, RpcError> {
        let git = |err: WorktreeError| err_code(WORKTREE_ERROR)(err);
        let draft = photo.draft().map_err(git)?;
        let held = join_into(&draft, joiner, current, (base, other))?;
        if !held.is_empty() {
            return Ok(Err(held));
        }
        Photo::commit(&draft, current, &self.config.identity())
            .map(Ok)
            .map_err(git)
    }

    /// How far the user is done with the work of agent `id`, when that is
    /// still behind `base`; `base` itself otherwise. It has the accepted code
    /// that `base` has.
    pub(crate) fn done_before(
        &self,
        store: &WorktreeStore,
        id: &str,
        base: &str,
    ) -> Result<String, RpcError> {
        let range = store.review_range(id).map_err(err_code(WORKTREE_ERROR))?;
        let done = self.review_base(store, id, &range)?;
        if !store.is_ancestor(done.as_str(), base) {
            return Ok(base.to_owned());
        }
        let done = self.with_accepted(store, done.as_str(), base)?;
        let done = self.done_with_test(store, id, done)?;
        Ok(done.as_str().to_owned())
    }
}

/// Joins the commits from `base` to `other` to `current` in `draft`, and
/// answers the files that could not be joined.
pub(crate) fn join_into(
    draft: &TreeDraft<'_>,
    joiner: &mut Joiner,
    current: &str,
    (base, other): (&str, &str),
) -> Result<Vec<Held>, RpcError> {
    let git = |err: WorktreeError| err_code(WORKTREE_ERROR)(err);
    let contested = draft.join(base, current, other).map_err(git)?;
    let mut plain_indices = Vec::new();
    let mut specs = Vec::new();
    for (idx, file) in contested.iter().enumerate() {
        if !file.is_plain() {
            continue;
        }
        let [base_oid, current_oid, other_oid] =
            file.sides().map(|side| side.as_ref().map(|s| s.blob));
        let current_side = joiner.read(current_oid)?;
        plain_indices.push(idx);
        specs.push(JoinSpec {
            path: &file.path,
            base: base_oid,
            current: current_side,
            other: other_oid,
        });
    }
    let outcomes = joiner.join_batch(specs)?;
    let mut outcome_by_idx: Vec<Option<JoinOutcome>> = vec![None; contested.len()];
    for (idx, outcome) in plain_indices.into_iter().zip(outcomes) {
        outcome_by_idx[idx] = Some(outcome);
    }
    let mut held = Vec::new();
    for (file, outcome) in contested.into_iter().zip(outcome_by_idx) {
        match outcome {
            None => held.push((file.path, NOT_A_FILE.to_owned())),
            Some(JoinOutcome::Joined { text, .. }) => {
                draft.put(&file.path, file.mode(), &text).map_err(git)?;
            }
            Some(JoinOutcome::Deleted) => draft.remove(&file.path).map_err(git)?,
            Some(JoinOutcome::Held(reason)) => {
                held.push((file.path, describe_hold_reason(&reason)));
            }
        }
    }
    Ok(held)
}
