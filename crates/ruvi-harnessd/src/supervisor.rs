//! Core supervisor state, global cross-project quotas, N:N `Task <-> Repo`
//! orchestration, worktree maintenance, and JSON-RPC dispatcher for
//! `ruvi-harnessd` (Ruvi ADR 0015).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use collective::capsule::TaskCapsule;
use collective::store::{CollectiveStore, StoreError};
use serde::Deserialize;
use serde_json::{Value, json};

pub use crate::quotas::{DEFAULT_MAX_GLOBAL_AGENTS, DEFAULT_MAX_GLOBAL_COMMANDS, GlobalQuotas};
use crate::quotas::{LeaseKind, QuotaEnforcer, QuotaError, QuotaSnapshot};
use crate::registry::{TaskAttachment, TaskRecord, TaskRepoRegistry};
use crate::worktrees::{DEFAULT_MAX_FINISHED_WORKTREES, RetentionPolicy, WorktreeStore};

/// Default agent name used when `task/attach_repo` provisions a worktree without
/// an explicit agent label.
const DEFAULT_ATTACH_AGENT: &str = "task";
/// JSON-RPC version string.
const JSONRPC_VERSION: &str = "2.0";
/// JSON-RPC error code: method not found.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC error code: invalid params.
pub const INVALID_PARAMS: i64 = -32602;
/// JSON-RPC error code: internal daemon error.
pub const INTERNAL_ERROR: i64 = -32603;
/// JSON-RPC error code: global agent, command, disk, token, or cost quota
/// exhausted.
pub const QUOTA_EXHAUSTED: i64 = -32001;
/// JSON-RPC error code: task/repository registry validation or confinement
/// failure.
pub const REGISTRY_ERROR: i64 = -32002;
/// JSON-RPC error code: git worktree operation failed.
pub const WORKTREE_ERROR: i64 = -32003;

type RpcError = (i64, String);
type RpcResult = Result<Value, RpcError>;

#[derive(Debug)]
struct SupervisorState {
    quotas: QuotaEnforcer,
    registry: TaskRepoRegistry,
}

/// Top-level supervisor state for `ruvi-harnessd`.
#[derive(Clone, Debug)]
pub struct Supervisor {
    collective: CollectiveStore,
    initial_quotas: GlobalQuotas,
    state: Arc<Mutex<SupervisorState>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcquireParams {
    task_id: String,
    kind: LeaseKind,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseParams {
    lease_id: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordUsageParams {
    tokens: u64,
    cost_micros: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskCreateParams {
    task_id: String,
    goal: String,
    #[serde(default)]
    constraints: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskAttachParams {
    task_id: String,
    repo_path: PathBuf,
    #[serde(default)]
    create_worktree: bool,
    #[serde(default)]
    agent_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskDetachParams {
    task_id: String,
    repo_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnlockStaleParams {
    repo_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PruneFinishedParams {
    repo_path: PathBuf,
    #[serde(default)]
    max_finished: Option<usize>,
}

impl Supervisor {
    /// Creates a new supervisor backed by `data_dir` and `quotas`.
    #[must_use]
    pub fn new(data_dir: impl Into<PathBuf>, quotas: GlobalQuotas) -> Self {
        let state = SupervisorState {
            quotas: QuotaEnforcer::new(quotas),
            registry: TaskRepoRegistry::new(),
        };
        Self {
            collective: CollectiveStore::new(data_dir),
            initial_quotas: quotas,
            state: Arc::new(Mutex::new(state)),
        }
    }

    /// The underlying standalone [`CollectiveStore`].
    #[must_use]
    pub fn collective(&self) -> &CollectiveStore {
        &self.collective
    }

    /// Configured global cross-project quotas.
    #[must_use]
    pub const fn quotas(&self) -> GlobalQuotas {
        self.initial_quotas
    }

    /// Current quota limits and consumption snapshot.
    #[must_use]
    pub fn quota_snapshot(&self) -> Option<QuotaSnapshot> {
        self.state.lock().ok().map(|s| s.quotas.snapshot())
    }

    /// Handles one daemon JSON-RPC request over the verified local socket.
    #[must_use]
    pub fn handle_request(&self, message: &Value) -> Option<Value> {
        let id = message.get("id")?.clone();
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return Some(json!({
                "jsonrpc": JSONRPC_VERSION,
                "id": id,
                "error": { "code": INVALID_PARAMS, "message": "missing method" }
            }));
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let result = self.dispatch(method, params);
        Some(match result {
            Ok(res) => json!({ "jsonrpc": JSONRPC_VERSION, "id": id, "result": res }),
            Err((code, msg)) => json!({
                "jsonrpc": JSONRPC_VERSION,
                "id": id,
                "error": { "code": code, "message": msg }
            }),
        })
    }

    fn dispatch(&self, method: &str, params: Value) -> RpcResult {
        match method {
            "daemon/ping" => Ok(json!({ "ok": true })),
            "daemon/status" => self.handle_status(),
            "quota/acquire" => self.handle_quota_acquire(params),
            "quota/release" => self.handle_quota_release(params),
            "quota/record_usage" => self.handle_quota_record(params),
            "task/create" => self.handle_task_create(params),
            "task/list" => self.handle_task_list(),
            "task/attach_repo" => self.handle_task_attach(params),
            "task/detach_repo" => self.handle_task_detach(params),
            "repo/list" => self.handle_repo_list(),
            "worktree/unlock_stale" => self.handle_unlock_stale(params),
            "worktree/prune_finished" => self.handle_prune_finished(params),
            _ => Err((METHOD_NOT_FOUND, format!("unknown method `{method}`"))),
        }
    }

    fn lock_state(&self) -> Result<MutexGuard<'_, SupervisorState>, RpcError> {
        self.state
            .lock()
            .map_err(|_| (INTERNAL_ERROR, "supervisor state lock poisoned".to_owned()))
    }

    fn handle_status(&self) -> RpcResult {
        let capsules = self.collective.list_capsules().map_or(0, |list| list.len());
        let state = self.lock_state()?;
        let quota_snapshot = state.quotas.snapshot();
        Ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "dataDir": self.collective.data_dir(),
            "capsules": capsules,
            "quotas": quota_snapshot.limits,
            "quotaSnapshot": quota_snapshot,
            "tasks": state.registry.list_tasks().len(),
            "repos": state.registry.list_repos().len(),
            "sharedRepos": state.registry.shared_repos().len(),
        }))
    }

    fn handle_quota_acquire(&self, params: Value) -> RpcResult {
        let req: AcquireParams = parse_params(params)?;
        let mut state = self.lock_state()?;
        let lease_id = match req.kind {
            LeaseKind::Agent => state.quotas.acquire_agent(req.task_id),
            LeaseKind::Command => state.quotas.acquire_command(req.task_id),
        }
        .map_err(map_quota_error)?;
        Ok(json!({
            "leaseId": lease_id,
            "snapshot": state.quotas.snapshot(),
        }))
    }

    fn handle_quota_release(&self, params: Value) -> RpcResult {
        let req: ReleaseParams = parse_params(params)?;
        let mut state = self.lock_state()?;
        let kind = state
            .quotas
            .release(req.lease_id)
            .map_err(map_quota_error)?;
        Ok(json!({
            "kind": kind,
            "snapshot": state.quotas.snapshot(),
        }))
    }

    fn handle_quota_record(&self, params: Value) -> RpcResult {
        let req: RecordUsageParams = parse_params(params)?;
        let mut state = self.lock_state()?;
        state
            .quotas
            .record_usage(req.tokens, req.cost_micros)
            .map_err(map_quota_error)?;
        Ok(json!({ "snapshot": state.quotas.snapshot() }))
    }

    fn handle_task_create(&self, params: Value) -> RpcResult {
        let req: TaskCreateParams = parse_params(params)?;
        let mut capsule =
            TaskCapsule::new(&req.task_id, &req.goal).map_err(err_code(REGISTRY_ERROR))?;
        capsule.constraints = req.constraints;

        let task_json = {
            let mut state = self.lock_state()?;
            if state.registry.get_task(&req.task_id).is_some() {
                return Err((
                    REGISTRY_ERROR,
                    format!("task `{}` already exists", req.task_id),
                ));
            }
            self.collective
                .save_capsule(&capsule)
                .map_err(err_code(INTERNAL_ERROR))?;
            let task = state
                .registry
                .create_task(&req.task_id, &req.goal)
                .map_err(err_code(REGISTRY_ERROR))?;
            serde_json::to_value(task).map_err(err_code(INTERNAL_ERROR))?
        };
        Ok(json!({ "task": task_json }))
    }

    fn handle_task_list(&self) -> RpcResult {
        let state = self.lock_state()?;
        let tasks = state.registry.list_tasks();
        Ok(json!({ "tasks": tasks }))
    }

    fn handle_task_attach(&self, params: Value) -> RpcResult {
        let req: TaskAttachParams = parse_params(params)?;
        {
            let state = self.lock_state()?;
            if state.registry.get_task(&req.task_id).is_none() {
                return Err((REGISTRY_ERROR, format!("unknown task `{}`", req.task_id)));
            }
        }
        let worktree = if req.create_worktree {
            let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
                .map_err(err_code(WORKTREE_ERROR))?;
            let agent = req.agent_name.as_deref().unwrap_or(DEFAULT_ATTACH_AGENT);
            let created = store.create(agent).map_err(err_code(WORKTREE_ERROR))?;
            Some((created.id, created.path))
        } else {
            None
        };

        let (attachment, shared, goal, repos) = {
            let mut state = self.lock_state()?;
            let (attachment, shared) = state
                .registry
                .attach_repo(&req.task_id, &req.repo_path, worktree)
                .map_err(err_code(REGISTRY_ERROR))?;
            let task = state
                .registry
                .get_task(&req.task_id)
                .ok_or_else(|| (REGISTRY_ERROR, format!("unknown task `{}`", req.task_id)))?;
            (attachment, shared, task.goal.clone(), capsule_repos(task))
        };
        self.sync_capsule_repos(&req.task_id, &goal, repos)?;
        Ok(json!({ "attachment": attachment, "shared": shared }))
    }

    fn handle_task_detach(&self, params: Value) -> RpcResult {
        let req: TaskDetachParams = parse_params(params)?;
        let (removed, goal, repos) = {
            let mut state = self.lock_state()?;
            let removed = state
                .registry
                .detach_repo(&req.task_id, &req.repo_id)
                .map_err(err_code(REGISTRY_ERROR))?;
            let task = state
                .registry
                .get_task(&req.task_id)
                .ok_or_else(|| (REGISTRY_ERROR, format!("unknown task `{}`", req.task_id)))?;
            (removed, task.goal.clone(), capsule_repos(task))
        };
        self.sync_capsule_repos(&req.task_id, &goal, repos)?;
        Ok(json!({ "removed": removed }))
    }

    fn handle_repo_list(&self) -> RpcResult {
        let state = self.lock_state()?;
        Ok(json!({ "repos": state.registry.list_repos() }))
    }

    fn handle_unlock_stale(&self, params: Value) -> RpcResult {
        let req: UnlockStaleParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let unlocked = store
            .unlock_stale_locks()
            .map_err(err_code(WORKTREE_ERROR))?;
        Ok(json!({ "unlocked": unlocked }))
    }

    fn handle_prune_finished(&self, params: Value) -> RpcResult {
        let req: PruneFinishedParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let policy = RetentionPolicy {
            max_finished_worktrees: req.max_finished.unwrap_or(DEFAULT_MAX_FINISHED_WORKTREES),
        };
        let removed: Vec<String> = store
            .prune_finished(policy)
            .map_err(err_code(WORKTREE_ERROR))?
            .into_iter()
            .map(|r| r.worktree.id)
            .collect();
        Ok(json!({ "removed": removed }))
    }

    fn sync_capsule_repos(
        &self,
        task_id: &str,
        goal: &str,
        repos: Vec<collective::capsule::AttachedRepo>,
    ) -> Result<(), RpcError> {
        let mut capsule = match self.collective.load_capsule(task_id) {
            Ok(existing) => existing,
            Err(StoreError::NotFound(_)) => {
                TaskCapsule::new(task_id, goal).map_err(|e| (INTERNAL_ERROR, e.to_string()))?
            }
            Err(err) => return Err((INTERNAL_ERROR, err.to_string())),
        };
        capsule.attached_repos = repos;
        self.collective
            .save_capsule(&capsule)
            .map_err(|e| (INTERNAL_ERROR, e.to_string()))?;
        Ok(())
    }
}

fn parse_params<T: for<'de> Deserialize<'de>>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|e| (INVALID_PARAMS, e.to_string()))
}

fn map_quota_error(err: QuotaError) -> RpcError {
    match err {
        QuotaError::UnknownLease(_) => (INVALID_PARAMS, err.to_string()),
        other => (QUOTA_EXHAUSTED, other.to_string()),
    }
}

fn capsule_repos(task: &TaskRecord) -> Vec<collective::capsule::AttachedRepo> {
    task.attached_repos
        .values()
        .map(TaskAttachment::to_capsule_repo)
        .collect()
}

fn err_code<E: std::fmt::Display>(code: i64) -> impl FnOnce(E) -> RpcError {
    move |err| (code, err.to_string())
}

#[cfg(test)]
#[path = "supervisor_tests.rs"]
mod tests;
