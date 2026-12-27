//! What the proofs of a review run on: the user's files as they are now with
//! the agent's work joined in (`docs/collective-design.md` §8, decision
//! 0029).

use crate::join::{JoinOutcome, describe_hold_reason};
use crate::supervisor::{RpcError, Supervisor, WORKTREE_ERROR, err_code};
use crate::supervisor_join::{BlobSource, JoinSpec, Joiner};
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
        plain_indices.push(idx);
        specs.push(JoinSpec {
            path: &file.path,
            base: base_oid,
            current: BlobSource::Oid(current_oid),
            other: other_oid,
        });
    }
    let mut held = Vec::new();
    let mut next_idx = 0usize;
    joiner.join_streaming(specs, |plain_pos, outcome| {
        let contested_idx = plain_indices[plain_pos];
        for skipped in &contested[next_idx..contested_idx] {
            held.push((skipped.path.clone(), NOT_A_FILE.to_owned()));
        }
        let file = &contested[contested_idx];
        match outcome {
            JoinOutcome::Joined { text, .. } => {
                draft.put(&file.path, file.mode(), &text).map_err(git)?;
            }
            JoinOutcome::Deleted => draft.remove(&file.path).map_err(git)?,
            JoinOutcome::Held(reason) => {
                held.push((file.path.clone(), describe_hold_reason(&reason)));
            }
        }
        next_idx = contested_idx + 1;
        Ok(())
    })?;
    for skipped in &contested[next_idx..] {
        held.push((skipped.path.clone(), NOT_A_FILE.to_owned()));
    }
    Ok(held)
}
