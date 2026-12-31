//! Where an agent starts, and where its review does when the agent got accepted code on the way
//! (decision 0041): the commit it would start at, with that code in it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::git_reader::{ObjectId, ObjectReader};
use crate::join::JoinOutcome;
use crate::supervisor::{REVIEW_ERROR, RpcError, Supervisor, WORKTREE_ERROR, err_code};
use crate::supervisor_join::Joiner;
use crate::worktrees::tree_draft::TreeDraft;
use crate::worktrees::{AcceptedCommit, WorktreeError, WorktreeStore};

/// Start of the names of the indexes these trees are put together in.
const INDEX_PREFIX: &str = "start-";

impl Supervisor {
    /// The commit a new agent starts at: the user's saved files.
    pub(crate) fn saved_start(&self, store: &WorktreeStore) -> Result<String, WorktreeError> {
        store.saved_files(&self.free_index(store), &self.config.identity())
    }

    /// The name of an index that nothing else uses.
    pub(crate) fn free_index(&self, store: &WorktreeStore) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        self.agents_dir(store)
            .join(format!("{INDEX_PREFIX}{number}"))
    }

    /// `start` with the accepted code that came after it, up to `tip`: a
    /// commit of the branch when nothing else is in between, and otherwise
    /// one on no branch, right on top of `start`.
    pub(crate) fn with_accepted(
        &self,
        store: &WorktreeStore,
        start: &str,
        tip: &str,
    ) -> Result<ObjectId, RpcError> {
        let git = |err| err_code(WORKTREE_ERROR)(err);
        let mut start = if store.is_ancestor(start, tip) {
            start.to_owned()
        } else {
            // One this made before.
            store.on_the_way(start, tip).map_err(git)?
        };
        let mut joiner = None;
        for accepted in store.accepted_between(&start, tip).map_err(git)? {
            start = if store.same_files(&start, &accepted.parent).map_err(git)? {
                accepted.id
            } else {
                self.add_accepted(
                    store,
                    &mut joiner,
                    || self.shared_store_reader(store),
                    &start,
                    &accepted,
                )?
            };
        }
        ObjectId::parse(&start).map_err(err_code(REVIEW_ERROR))
    }

    /// Commits `start` with what `accepted` brought. A file that can't be
    /// joined stays as it is in `start`, and the review shows more of it.
    fn add_accepted<R: ObjectReader>(
        &self,
        store: &WorktreeStore,
        joiner: &mut Option<Joiner<R>>,
        mut open_reader: impl FnMut() -> R,
        start: &str,
        accepted: &AcceptedCommit,
    ) -> Result<String, RpcError> {
        let git = |err| err_code(WORKTREE_ERROR)(err);
        let draft = TreeDraft::new(store, self.free_index(store)).map_err(git)?;
        let contested = draft
            .join(&accepted.parent, start, &accepted.id)
            .map_err(git)?;
        for file in contested {
            if !file.is_plain() {
                draft.keep_current(&file).map_err(git)?;
                continue;
            }
            let joiner = match joiner {
                Some(joiner) => joiner,
                None => joiner.insert(self.joiner(open_reader())?),
            };
            let [base, current, other] = file.sides().map(|side| side.as_ref().map(|s| s.blob));
            let current = joiner.read(current)?;
            match joiner.join(&file.path, base, &current, other)? {
                JoinOutcome::Joined { text, .. } => draft.put(&file.path, file.mode(), &text),
                JoinOutcome::Deleted => draft.remove(&file.path),
                JoinOutcome::Held(_) => draft.keep_current(&file),
            }
            .map_err(git)?;
        }
        WorktreeStore::commit_accepted(&draft, start, &self.config.identity()).map_err(git)
    }
}
