//! `chat/waiting`: the saved chats whose agent did work that the user has not
//! reviewed (harness decision `0125`). A review lives in Ruvi, so after Ruvi
//! closes only this says that one is due.

use std::path::Path;

use serde_json::{Value, json};

use crate::agent_activity::AgentState;
use crate::chats::{Chat, WorksFor};
use crate::config::WritePolicy;
use crate::supervisor::{
    CHAT_ERROR, RpcError, RpcResult, Supervisor, WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_chats::ChatListParams;
use crate::supervisor_project_chat::is_project_chat;
use crate::worktrees::{AgentWorktree, WorktreeSnapshot, WorktreeStore};

impl Supervisor {
    /// Answers `{ chats: [{ id, title }] }`, the one used last first. It asks
    /// git about each chat with a worktree, so it is a call of its own and
    /// not a part of `chat/list`.
    ///
    /// Left out are the chats that open no review: while a turn runs, whose
    /// end opens one, and those of a team, whose goal says what waits.
    pub(crate) fn handle_chat_waiting(&self, params: Value) -> RpcResult {
        let req: ChatListParams = parse_params(params)?;
        if self.config.write_policy != WritePolicy::Review {
            return Ok(json!({ "chats": [] }));
        }
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let root = store.repo_root();
        let chats = self.chats.list(root).map_err(err_code(CHAT_ERROR))?;
        let snapshot = store.waiting_snapshot().map_err(err_code(WORKTREE_ERROR))?;
        let waits = |chat: &Chat| {
            let own = snapshot.worktrees.get(&chat.id);
            own.is_some_and(|own| {
                chat.works_for != WorksFor::Team
                    && !is_project_chat(&chat.id)
                    && !self.has_turn(root, &chat.id)
                    // One that git can't read must not hide the others.
                    && Self::has_unreviewed_in(&store, &snapshot, chat, own).unwrap_or(false)
            })
        };
        let waiting = chats.into_iter().filter(waits);
        let waiting = waiting.map(|chat| json!({ "id": chat.id, "title": chat.title }));
        Ok(json!({ "chats": waiting.collect::<Vec<_>>() }))
    }

    /// How many files of the agent `id` wait for the user's review.
    pub(crate) fn files_to_review(&self, root: &Path, id: &str) -> Result<usize, RpcError> {
        if self.config.write_policy != WritePolicy::Review {
            return Ok(0);
        }
        let problem = |err| err_code(WORKTREE_ERROR)(err);
        let store = WorktreeStore::open(root, self.collective.data_dir()).map_err(problem)?;
        let own = store.get(id).map_err(problem)?;
        if !self.has_unreviewed(&store, &own)? {
            return Ok(0);
        }
        let range = store.review_range(id).map_err(problem)?;
        let base = self.review_base(&store, id, &range)?;
        let (_, _, work) = self.work_after(&store, id, base.as_str(), &range.tip)?;
        Ok(work.changed.len())
    }

    fn has_turn(&self, root: &Path, id: &str) -> bool {
        let slot = self.agents.get(root, id);
        slot.is_some_and(|slot| slot.activity.doing().state != AgentState::Idle)
    }

    /// Whether `review/prepare` would have something of the agent in `own`.
    fn has_unreviewed(&self, store: &WorktreeStore, own: &AgentWorktree) -> Result<bool, RpcError> {
        if !own.missing
            && store
                .has_uncommitted(own)
                .map_err(err_code(WORKTREE_ERROR))?
        {
            return Ok(true);
        }
        let range = store
            .review_range(&own.id)
            .map_err(err_code(WORKTREE_ERROR))?;
        let base = self.review_base(store, &own.id, &range)?;
        if base.as_str() == range.tip {
            return Ok(false);
        }
        store
            .has_work_after(base.as_str(), &own.branch)
            .map_err(err_code(WORKTREE_ERROR))
    }

    /// Like [`Self::has_unreviewed`], using pre-fetched repository metadata in
    /// `snapshot` and the already-loaded `chat`.
    fn has_unreviewed_in(
        store: &WorktreeStore,
        snapshot: &WorktreeSnapshot,
        chat: &Chat,
        own: &AgentWorktree,
    ) -> Result<bool, RpcError> {
        if !own.missing
            && store
                .has_uncommitted(own)
                .map_err(err_code(WORKTREE_ERROR))?
        {
            return Ok(true);
        }
        let range = store
            .review_range_in(snapshot, &own.id)
            .map_err(err_code(WORKTREE_ERROR))?;
        let base = Self::review_base_for(store, chat.reviewed.as_deref(), &range)?;
        if base.as_str() == range.tip {
            return Ok(false);
        }
        store
            .has_work_after(base.as_str(), &own.branch)
            .map_err(err_code(WORKTREE_ERROR))
    }
}

#[cfg(test)]
#[path = "supervisor_chats_waiting_tests.rs"]
mod tests;
