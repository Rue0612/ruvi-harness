//! Core supervisor state, trusted user policy, global cross-project quotas,
//! N:N `Task <-> Repo` orchestration, worktree maintenance, and JSON-RPC
//! dispatcher for `ruvi-harnessd` (Ruvi ADR 0015).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use collective::capsule::TaskCapsule;
use collective::store::CollectiveStore;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents::AgentTable;
use crate::cartography::CartographyState;
use crate::chats::Chats;
use crate::config::HarnessConfig;
use crate::config_agents::default_sidecars_dir;
use crate::explain::PendingExplains;
use crate::limits::Limits;
use crate::models::Models;
use crate::peer::PeerAsk;
pub use crate::quotas::{DEFAULT_MAX_GLOBAL_AGENTS, DEFAULT_MAX_GLOBAL_COMMANDS, GlobalQuotas};
use crate::quotas::{LeaseKind, QuotaEnforcer, QuotaError, QuotaSnapshot};
use crate::registry::{TaskAttachment, TaskRecord, TaskRepoRegistry};
use crate::sign_in_start::SigningIn;
use crate::supervisor_chats::CHAT_METHODS;
use crate::supervisor_repo_cache::RepoRootCache;
use crate::supervisor_sign_in::SIGN_IN_METHODS;
use crate::supervisor_team::TEAM_METHODS;
use crate::supervisor_turns::TURN_METHODS;
use crate::team_areas::ProjectAreas;
use crate::team_files::TeamFiles;
use crate::team_goals::Goals;
use crate::worktrees::WorktreeStore;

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
/// JSON-RPC error code: an agent could not start or its backend failed.
pub const AGENT_ERROR: i64 = -32004;
/// JSON-RPC error code: the review of an agent's work could not be read.
pub const REVIEW_ERROR: i64 = -32005;
/// JSON-RPC error code: a saved chat could not be used.
pub const CHAT_ERROR: i64 = -32007;
/// JSON-RPC error code: a queued request was cancelled before it ran.
pub const CANCELLED: i64 = -32006;
/// Nobody is signed in to the agent's provider.
pub const NOT_SIGNED_IN: i64 = -32008;

pub(crate) type RpcError = (i64, String);
pub(crate) type RpcResult = Result<Value, RpcError>;

#[derive(Debug)]
struct SupervisorState {
    quotas: QuotaEnforcer,
    registry: TaskRepoRegistry,
}

/// Top-level supervisor state for `ruvi-harnessd`.
#[derive(Clone, Debug)]
pub struct Supervisor {
    pub(crate) collective: CollectiveStore,
    pub(crate) config: HarnessConfig,
    initial_quotas: GlobalQuotas,
    state: Arc<Mutex<SupervisorState>>,
    pub(crate) agents: AgentTable,
    pub(crate) trampoline: Option<PathBuf>,
    /// Ruvi's plugin sidecar directory, where agent drivers are installed.
    pub(crate) sidecars_dir: PathBuf,
    /// Shared blob/tree symbol caches and per-repository git readers.
    pub(crate) cartography: CartographyState,
    /// Explanations waiting for their agent's turn.
    pub(crate) explains: PendingExplains,
    /// The chats kept on disk.
    pub(crate) chats: Chats,
    /// Bounded cache of verified `repo_path -> repo_root` resolutions.
    pub(crate) repo_cache: RepoRootCache,
    /// What teams of agents work on.
    pub(crate) goals: Goals,
    /// The spending limits the user chose.
    pub(crate) limits: Limits,
    /// The AI models the user chose.
    pub(crate) models: Models,
    /// The sign-in that waits for the user.
    pub(crate) signing_in: Arc<SigningIn>,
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

impl Supervisor {
    /// Creates a new supervisor backed by `data_dir` and `quotas` using
    /// default [`HarnessConfig`] identity and policy fields.
    #[must_use]
    pub fn new(data_dir: impl Into<PathBuf>, quotas: GlobalQuotas) -> Self {
        let config = HarnessConfig {
            max_global_agents: quotas.max_global_agents,
            max_global_commands: quotas.max_global_commands,
            max_disk_bytes: quotas.max_disk_bytes,
            max_session_tokens: quotas.max_session_tokens,
            max_session_cost_micros: quotas.max_session_cost_micros,
            ..HarnessConfig::default()
        };
        Self::with_config(data_dir, config)
    }

    /// Creates a new supervisor configured directly from trusted `config`.
    #[must_use]
    pub fn with_config(data_dir: impl Into<PathBuf>, config: HarnessConfig) -> Self {
        let initial_quotas = config.global_quotas();
        let collective = CollectiveStore::new(data_dir);
        let limits = Limits::new(collective.data_dir());
        let state = SupervisorState {
            quotas: QuotaEnforcer::new(limits.saved().over(initial_quotas)),
            registry: TaskRepoRegistry::new(),
        };
        let agents = AgentTable::default();
        let areas = ProjectAreas::new(collective.data_dir());
        let team_files = TeamFiles::new(collective.data_dir(), config.saved_chats_days);
        Self {
            goals: Goals::new(Arc::clone(agents.changes()), team_files, areas),
            chats: Chats::new(collective.data_dir()),
            models: Models::new(collective.data_dir()),
            limits,
            repo_cache: RepoRootCache::default(),
            collective,
            config,
            initial_quotas,
            state: Arc::new(Mutex::new(state)),
            agents,
            trampoline: std::env::current_exe().ok(),
            sidecars_dir: default_sidecars_dir(),
            cartography: CartographyState::default(),
            explains: PendingExplains::default(),
            signing_in: Arc::default(),
        }
    }

    /// Uses `trampoline` as the `sandbox-exec` executable for agents
    /// (default: this process's own executable).
    #[must_use]
    pub fn with_trampoline(mut self, trampoline: PathBuf) -> Self {
        self.trampoline = Some(trampoline);
        self
    }

    /// Looks for Ruvi-installed agent drivers in `dir` (default:
    /// [`default_sidecars_dir`]).
    #[must_use]
    pub fn with_sidecars_dir(mut self, dir: PathBuf) -> Self {
        self.sidecars_dir = dir;
        self
    }

    /// The underlying standalone [`CollectiveStore`].
    #[must_use]
    pub fn collective(&self) -> &CollectiveStore {
        &self.collective
    }

    /// Trusted configuration loaded by the daemon.
    #[must_use]
    pub const fn config(&self) -> &HarnessConfig {
        &self.config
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
        self.handle_request_with(message, None)
    }

    /// Like [`Self::handle_request`], with the client end of the connection
    /// so a request can ask the client a question while it runs (harness ADR
    /// `0004`). Only `agent/prompt` with `confirm: true` does, and the
    /// `turn/watch` that shows its turn.
    pub fn handle_request_with(
        &self,
        message: &Value,
        peer: Option<&mut dyn PeerAsk>,
    ) -> Option<Value> {
        let id = message.get("id")?.clone();
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return Some(json!({
                "jsonrpc": JSONRPC_VERSION,
                "id": id,
                "error": { "code": INVALID_PARAMS, "message": "missing method" }
            }));
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let result = self.dispatch(method, params, peer);
        Some(match result {
            Ok(res) => json!({ "jsonrpc": JSONRPC_VERSION, "id": id, "result": res }),
            Err((code, msg)) => json!({
                "jsonrpc": JSONRPC_VERSION,
                "id": id,
                "error": { "code": code, "message": msg }
            }),
        })
    }

    fn dispatch(&self, method: &str, params: Value, peer: Option<&mut dyn PeerAsk>) -> RpcResult {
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
            "task/record_turn" => self.handle_task_record_turn(params),
            "task/quota_exhausted" => self.handle_task_quota_exhausted(params),
            "task/resume" => self.handle_task_resume(params),
            "repo/list" => self.handle_repo_list(),
            "worktree/new" => self.handle_worktree_new(params),
            "worktree/list" => self.handle_worktree_list(params),
            "worktree/get" => self.handle_worktree_get(params),
            "worktree/checkpoint" => self.handle_worktree_checkpoint(params),
            "worktree/remove" => self.handle_worktree_remove(params),
            "worktree/unlock_stale" => self.handle_unlock_stale(params),
            "worktree/prune_finished" => self.handle_prune_finished(params),
            "review/prepare" => self.handle_review_prepare(params),
            "review/join" => self.handle_review_join(params),
            "review/proofs" => self.handle_review_proofs(params),
            "review/mutants" => self.handle_review_mutants(params),
            "review/explain" => self.handle_review_explain(params),
            "review/words" => self.handle_review_words(params),
            "review/explain_cancel" => self.handle_review_explain_cancel(&params),
            "agent/start" => self.handle_agent_start(params),
            "agent/prompt" => self.handle_agent_prompt(params, peer),
            "agent/cancel" => self.handle_agent_cancel(params),
            "agent/stop" => self.handle_agent_stop(params),
            "agent/accepted" => self.handle_agent_accepted(params),
            "agent/list" => Ok(self.handle_agent_list(&params)),
            "agent/model" => self.handle_agent_model(params),
            "model/list" => Ok(self.handle_model_ask(&params)),
            "model/set" => self.handle_model_set(params),
            _ if method.starts_with(SIGN_IN_METHODS) => self.dispatch_sign_in(method, params, peer),
            "limit/list" => self.handle_limit_list(params),
            "limit/set" => self.handle_limit_set(params),
            _ if method.starts_with(CHAT_METHODS) => self.dispatch_chat(method, params),
            _ if method.starts_with(TURN_METHODS) => self.dispatch_turn(method, params, peer),
            _ if method.starts_with(TEAM_METHODS) => self.dispatch_team(method, params),
            "backend/list" => Ok(self.handle_backend_list()),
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
            "writePolicy": self.config.write_policy,
            "onQuotaExhausted": self.config.on_quota_exhausted,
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
}

pub(crate) fn parse_params<T: for<'de> Deserialize<'de>>(params: Value) -> Result<T, RpcError> {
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

pub(crate) fn err_code<E: std::fmt::Display>(code: i64) -> impl FnOnce(E) -> RpcError {
    move |err| (code, err.to_string())
}

#[path = "supervisor_leases.rs"]
pub(crate) mod leases;
#[path = "supervisor_limits.rs"]
mod limits;

#[cfg(test)]
#[path = "supervisor_tests.rs"]
mod tests;
