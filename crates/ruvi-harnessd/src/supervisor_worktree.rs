//! Worktree JSON-RPC handlers on [`Supervisor`], using trusted
//! [`crate::config::HarnessConfig`] identity, retention, and default checkpoint
//! messages.

use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::chats::ChatKey;
use crate::worktrees::{RetentionPolicy, WorktreeStore};

use crate::supervisor::{RpcResult, Supervisor, WORKTREE_ERROR, err_code, parse_params};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoOnlyParams {
    repo_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeNewParams {
    repo_path: PathBuf,
    agent: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeIdParams {
    repo_path: PathBuf,
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeCheckpointParams {
    repo_path: PathBuf,
    id: String,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeRemoveParams {
    repo_path: PathBuf,
    id: String,
    #[serde(default)]
    discard: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PruneFinishedParams {
    repo_path: PathBuf,
    #[serde(default)]
    max_finished: Option<usize>,
}

impl Supervisor {
    pub(crate) fn handle_worktree_new(&self, params: Value) -> RpcResult {
        let req: WorktreeNewParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let worktree = store.create(&req.agent).map_err(err_code(WORKTREE_ERROR))?;
        Ok(json!({ "worktree": worktree }))
    }

    pub(crate) fn handle_worktree_list(&self, params: Value) -> RpcResult {
        let req: RepoOnlyParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let worktrees = store.list().map_err(err_code(WORKTREE_ERROR))?;
        Ok(json!({ "worktrees": worktrees }))
    }

    pub(crate) fn handle_worktree_get(&self, params: Value) -> RpcResult {
        let req: WorktreeIdParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let worktree = store.get(&req.id).map_err(err_code(WORKTREE_ERROR))?;
        Ok(json!({ "worktree": worktree }))
    }

    pub(crate) fn handle_worktree_checkpoint(&self, params: Value) -> RpcResult {
        let req: WorktreeCheckpointParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let message = req
            .message
            .as_deref()
            .unwrap_or(&self.config.checkpoint_message);
        let commit = store
            .checkpoint(&req.id, message, &self.config.identity())
            .map_err(err_code(WORKTREE_ERROR))?;
        Ok(json!({ "commit": commit }))
    }

    pub(crate) fn handle_worktree_remove(&self, params: Value) -> RpcResult {
        let req: WorktreeRemoveParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        // Nothing starts the agent while the worktree goes.
        let _hold = ChatKey::new(store.repo_root(), &req.id)
            .and_then(|key| self.chats.hold(&key))
            .map_err(err_code(WORKTREE_ERROR))?;
        if let Some(goal) = self.goals.goal_with(store.repo_root(), &req.id) {
            let id = &req.id;
            let problem = format!(
                "`{id}` has a task of the goal \"{goal}\"; stop that goal on the map of teams first"
            );
            return Err((WORKTREE_ERROR, problem));
        }
        store
            .unlock_left(&req.id)
            .map_err(err_code(WORKTREE_ERROR))?;
        let removed = store
            .remove(&req.id, req.discard)
            .map_err(err_code(WORKTREE_ERROR))?;
        let proofs_kept = self.sweep_proofs(&store);
        Ok(json!({
            "worktree": removed.worktree,
            "branchKept": removed.branch_kept.map(|e| e.to_string()),
            "proofsKept": proofs_kept,
        }))
    }

    pub(crate) fn handle_unlock_stale(&self, params: Value) -> RpcResult {
        let req: RepoOnlyParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let unlocked = store
            .unlock_stale_locks()
            .map_err(err_code(WORKTREE_ERROR))?;
        Ok(json!({ "unlocked": unlocked }))
    }

    pub(crate) fn handle_prune_finished(&self, params: Value) -> RpcResult {
        let req: PruneFinishedParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let policy = RetentionPolicy {
            max_finished_worktrees: req
                .max_finished
                .unwrap_or(self.config.max_finished_worktrees),
        };
        let removed: Vec<String> = store
            .prune_finished(policy)
            .map_err(err_code(WORKTREE_ERROR))?
            .into_iter()
            .map(|r| r.worktree.id)
            .collect();
        let proofs_kept = self.sweep_proofs(&store);
        Ok(json!({ "removed": removed, "proofsKept": proofs_kept }))
    }
}

#[cfg(test)]
#[path = "supervisor_worktree_tests.rs"]
mod tests;
