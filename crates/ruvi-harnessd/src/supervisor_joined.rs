//! What the proofs of a review run on: the user's files as they are now with
//! the agent's work joined in (`docs/collective-design.md` §8, decision
//! 0029).

use crate::agent_accepted::AcceptedFile;
use crate::git_reader::{ObjectId, ObjectReader};
use crate::join::{JoinOutcome, describe_hold_reason};
use crate::supervisor::{REVIEW_ERROR, RpcError, Supervisor, WORKTREE_ERROR, err_code};
use crate::supervisor_join::Joiner;
use crate::worktrees::photo::{OpenText, Photo};
use crate::worktrees::tree_draft::{Contested, TreeDraft};
use crate::worktrees::{ReviewRange, WorktreeError, WorktreeStore};

/// Why a link or a submodule that both sides changed isn't joined.
const NOT_A_FILE: &str = "a link or a submodule changed on both sides";

/// The agent's commits a review is about.
pub(crate) struct Work<'a> {
    /// Where the agent's work starts.
    pub start: &'a str,
    /// How far the user is done with the agent's work.
    pub done: &'a str,
    /// Where the review starts: after `done` when an earlier one still waits.
    pub base: &'a str,
    /// Where it ends.
    pub head: &'a str,
    /// What a pull request of the agent's chat has and the user's files lack.
    pub sent: &'a [AcceptedFile],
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
    /// on disk and with what a pull request has, and joins `work` to them. When a file can't be joined there
    /// is nothing whole to test: answers those files instead.
    pub(crate) fn join_with_files<R: ObjectReader>(
        &self,
        photo: &Photo<'_>,
        joiner: &mut Joiner<R>,
        open: &[OpenText],
        work: &Work<'_>,
    ) -> Result<Result<Joined, Vec<Held>>, RpcError> {
        let ignored = photo
            .project()
            .ignore_rules()
            .map_err(err_code(WORKTREE_ERROR))?;
        let files = photo
            .take(open, &ignored, &self.config.identity())
            .map_err(err_code(WORKTREE_ERROR))?;
        let files = match self.with_sent(photo, joiner, files, work.sent)? {
            Ok(files) => files,
            Err(held) => return Ok(Err(held)),
        };
        let before = if work.done == work.base {
            files.clone()
        } else {
            match self.join_commits(photo, joiner, &files, work.start, (work.done, work.base))? {
                Ok(before) => before,
                Err(held) => return Ok(Err(held)),
            }
        };
        let after = self.join_commits(photo, joiner, &files, work.start, (work.done, work.head))?;
        Ok(after.map(|after| Joined { before, after }))
    }

    /// Joins the agent's commits from `base` to `other` to `current`. Its
    /// work starts at `start`.
    fn join_commits<R: ObjectReader>(
        &self,
        photo: &Photo<'_>,
        joiner: &mut Joiner<R>,
        current: &str,
        start: &str,
        (base, other): (&str, &str),
    ) -> Result<Result<String, Vec<Held>>, RpcError> {
        let git = |err: WorktreeError| err_code(WORKTREE_ERROR)(err);
        let draft = photo.draft().map_err(git)?;
        let held = join_into(&draft, joiner, current, Some(start), (base, other))?;
        if !held.is_empty() {
            return Ok(Err(held));
        }
        Photo::commit(&draft, current, &self.config.identity())
            .map(Ok)
            .map_err(git)
    }

    /// How far the user is done with the work of agent `id` in `range`, when that is
    /// still behind `base`; `base` itself otherwise. It has the accepted code
    /// that `base` has.
    pub(crate) fn done_before(
        &self,
        store: &WorktreeStore,
        id: &str,
        range: &ReviewRange,
        base: &str,
    ) -> Result<String, RpcError> {
        let done = self.review_base(store, id, range)?;
        if !store.is_ancestor(done.as_str(), base) {
            return Ok(base.to_owned());
        }
        let done = self.with_accepted(store, done.as_str(), base)?;
        let done = self.done_with_test(store, id, done)?;
        Ok(done.as_str().to_owned())
    }
}

/// Joins the commits from `base` to `other` to `current` in `draft`, and
/// answers the files that could not be joined. With `start`, where the work
/// starts, a version from before `base` may take its place, as in the review.
pub(crate) fn join_into<R: ObjectReader>(
    draft: &TreeDraft<'_>,
    joiner: &mut Joiner<R>,
    current: &str,
    start: Option<&str>,
    (base, other): (&str, &str),
) -> Result<Vec<Held>, RpcError> {
    let git = |err: WorktreeError| err_code(WORKTREE_ERROR)(err);
    let commit = |id: &str| ObjectId::parse(id).map_err(err_code(REVIEW_ERROR));
    let work = match start {
        Some(start) => Some((commit(start)?, commit(other)?)),
        None => None,
    };
    let mut held = Vec::new();
    for file in draft.join(base, current, other).map_err(git)? {
        match join_file(joiner, &file, work)? {
            Ok(Some(text)) => draft.put(&file.path, file.mode(), &text).map_err(git)?,
            Ok(None) => draft.remove(&file.path).map_err(git)?,
            Err(why) => held.push((file.path, why)),
        }
    }
    Ok(held)
}

/// The joined text of `file`, none when it goes away, or why it is held.
fn join_file<R: ObjectReader>(
    joiner: &mut Joiner<R>,
    file: &Contested,
    work: Option<(ObjectId, ObjectId)>,
) -> Result<Result<Option<String>, String>, RpcError> {
    if !file.is_plain() {
        return Ok(Err(NOT_A_FILE.to_owned()));
    }
    let [base, current, other] = file.sides().map(|side| side.as_ref().map(|s| s.blob));
    let current = joiner.read(current)?;
    let outcome = match work {
        Some(work) => joiner.join_work(&file.path, (base, other), &current, work),
        None => joiner.join(&file.path, base, &current, other),
    };
    Ok(match outcome? {
        JoinOutcome::Joined { text, .. } => Ok(Some(text)),
        JoinOutcome::Deleted => Ok(None),
        JoinOutcome::Held(reason) => Err(describe_hold_reason(&reason)),
    })
}
