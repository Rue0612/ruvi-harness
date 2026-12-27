//! Where an agent starts, and where its review does when the agent got accepted code on the way
//! (decision 0041): the commit it would start at, with that code in it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::git_reader::ObjectId;
use crate::join::JoinOutcome;
use crate::supervisor::{REVIEW_ERROR, RpcError, Supervisor, WORKTREE_ERROR, err_code};
use crate::supervisor_join::{BlobSource, JoinSpec, Joiner};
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
                self.add_accepted(store, &mut joiner, &start, &accepted)?
            };
        }
        ObjectId::parse(&start).map_err(err_code(REVIEW_ERROR))
    }

    /// Commits `start` with what `accepted` brought. A file that can't be
    /// joined stays as it is in `start`, and the review shows more of it.
    fn add_accepted(
        &self,
        store: &WorktreeStore,
        joiner: &mut Option<Joiner>,
        start: &str,
        accepted: &AcceptedCommit,
    ) -> Result<String, RpcError> {
        let git = |err| err_code(WORKTREE_ERROR)(err);
        let draft = TreeDraft::new(store, self.free_index(store)).map_err(git)?;
        let contested = draft
            .join(&accepted.parent, start, &accepted.id)
            .map_err(git)?;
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
        let mut next_idx = 0usize;
        if !specs.is_empty() {
            let joiner = match joiner {
                Some(joiner) => joiner,
                None => joiner.insert(self.joiner(self.object_reader(store)?)?),
            };
            joiner.join_streaming(specs, |plain_pos, outcome| {
                let contested_idx = plain_indices[plain_pos];
                for skipped in &contested[next_idx..contested_idx] {
                    draft.keep_current(skipped).map_err(git)?;
                }
                let file = &contested[contested_idx];
                match outcome {
                    JoinOutcome::Joined { text, .. } => draft.put(&file.path, file.mode(), &text),
                    JoinOutcome::Deleted => draft.remove(&file.path),
                    JoinOutcome::Held(_) => draft.keep_current(file),
                }
                .map_err(git)?;
                next_idx = contested_idx + 1;
                Ok(())
            })?;
        }
        for skipped in &contested[next_idx..] {
            draft.keep_current(skipped).map_err(git)?;
        }
        WorktreeStore::commit_accepted(&draft, start, &self.config.identity()).map_err(git)
    }
}
