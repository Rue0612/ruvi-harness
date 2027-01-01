//! Core supervisor state, trusted user policy, global cross-project quotas,
//! N:N `Task <-> Repo` orchestration, worktree maintenance, and JSON-RPC
//! dispatcher for `ruvi-harnessd` (Ruvi ADR 0015).

use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, MutexGuard};

use collective::store::CollectiveStore;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_help::HelpStore;
use crate::agent_pull_request::PullWishes;
use crate::agents::AgentTable;
use crate::allowed::requests::AccessRequests;
use crate::allowed::store::AllowedCommands;
use crate::cartography::CartographyState;
use crate::chats::Chats;
use crate::config::HarnessConfig;
use crate::config_agents::default_sidecars_dir;
use crate::disk::DiskUse;
use crate::explain::PendingExplains;
use crate::lifetime::Lifetime;
use crate::limits::Limits;
use crate::models::Models;
use crate::notices::Notices;
use crate::organizing::Organizing;
use crate::peer::PeerAsk;
use crate::plan_left::LastPlans;
use crate::plan_limits::PlanLimits;
use crate::project_chat::ProjectChats;
use crate::project_memory::ProjectMemories;
pub use crate::quotas::{DEFAULT_MAX_GLOBAL_AGENTS, DEFAULT_MAX_GLOBAL_COMMANDS, GlobalQuotas};
use crate::quotas::{QuotaEnforcer, QuotaError, QuotaSnapshot};
use crate::registry::TaskRepoRegistry;
use crate::shared::SharedDir;
use crate::sign_in_start::SigningIn;
use crate::supervisor_access::ACCESS_METHODS;
use crate::supervisor_chats::CHAT_METHODS;
use crate::supervisor_code_map::CODE_METHODS;
use crate::supervisor_project_chat::PROJECT_CHAT_METHODS;
use crate::supervisor_proof_runs::Proven;
use crate::supervisor_repo_cache::RepoRootCache;
use crate::supervisor_roadmap::ROADMAP_METHODS;
use crate::supervisor_sign_in::SIGN_IN_METHODS;
use crate::supervisor_team::TEAM_METHODS;
use crate::supervisor_turns::TURN_METHODS;
use crate::team_areas::ProjectAreas;
use crate::team_files::TeamFiles;
use crate::team_goals::Goals;

/// JSON-RPC version string.
const JSONRPC_VERSION: &str = "2.0";
/// JSON-RPC error code: method not found.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC error code: invalid params.
pub const INVALID_PARAMS: i64 = -32602;
/// JSON-RPC error code: internal daemon error.
pub const INTERNAL_ERROR: i64 = -32603;
/// JSON-RPC error code: global disk, token, or cost quota exhausted, or not
/// known.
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
/// The daemon makes place for another one. The request was not done: send it
/// again once the next daemon runs.
pub const RESTARTING: i64 = -32009;
/// All places for agents or commands are taken, or another project's service
/// has what all of them share for too long. The request was not done, and may
/// work in a moment.
pub const NOT_NOW: i64 = -32010;

/// The agent's provider no longer has the conversation. Nothing of the message
/// reached it: `chat/start_over`, then send it again.
pub const CONVERSATION_LOST: i64 = -32011;

pub(crate) type RpcError = (i64, String);
pub(crate) type RpcResult = Result<Value, RpcError>;

#[derive(Debug)]
struct SupervisorState {
    registry: TaskRepoRegistry,
}

/// Top-level supervisor state for `ruvi-harnessd`.
#[derive(Clone, Debug)]
pub struct Supervisor {
    pub(crate) collective: CollectiveStore,
    pub(crate) config: HarnessConfig,
    initial_quotas: GlobalQuotas,
    /// Apart from `state`: it may wait for the services of other projects.
    pub(crate) quotas: Arc<QuotaEnforcer>,
    state: Arc<Mutex<SupervisorState>>,
    pub(crate) agents: AgentTable,
    pub(crate) own_program: Option<PathBuf>,
    /// Ruvi's plugin sidecar directory, where agent drivers are installed.
    pub(crate) sidecars_dir: PathBuf,
    /// Shared blob/tree symbol caches and per-repository git readers.
    pub(crate) cartography: CartographyState,
    /// Explanations waiting for their agent's turn.
    pub(crate) explains: PendingExplains,
    /// What open reviews showed on files that may come again.
    pub(crate) proven: Proven,
    /// The chats kept on disk.
    pub(crate) chats: Chats,
    /// The project's chat, and its answers that run.
    pub(crate) project_chats: ProjectChats,
    pub(crate) organizing: Organizing,
    /// What agents found out about each project.
    pub(crate) memories: ProjectMemories,
    /// Bounded cache of verified `repo_path -> repo_root` resolutions.
    pub(crate) repo_cache: RepoRootCache,
    /// What teams of agents work on.
    pub(crate) goals: Goals,
    /// The commands the user allowed in each project.
    pub(crate) allowed: AllowedCommands,
    /// What agents asked access for, and what they may run once.
    pub(crate) requests: AccessRequests,
    /// The spending limits the user chose.
    pub(crate) limits: Limits,
    /// What the user wants to be told of.
    pub(crate) notices: Notices,
    /// The plans that ran out.
    pub(crate) plans: PlanLimits,
    /// What was left of the plans, when somebody last looked.
    pub(crate) last_plans: LastPlans,
    /// The AI models the user chose.
    pub(crate) models: Models,
    /// The sign-in that waits for the user.
    pub(crate) signing_in: Arc<SigningIn>,
    /// Ruvi's help, for every agent.
    pub(crate) help: HelpStore,
    /// The chats whose last turn was for a pull request.
    pub(crate) pull_wishes: PullWishes,
    /// What keeps the daemon alive.
    pub(crate) life: Lifetime,
    /// How many times the plan of the project changed since the start.
    pub(crate) plan_changes: Arc<AtomicU64>,
    /// What the services of all projects share.
    pub(crate) shared: SharedDir,
    /// The file `config` comes from.
    config_file: Option<PathBuf>,
}

impl Supervisor {
    /// Creates a new supervisor backed by `data_dir` and `quotas` using
    /// default [`HarnessConfig`] identity and policy fields.
    #[must_use]
    pub fn new(data_dir: impl Into<PathBuf>, quotas: GlobalQuotas) -> Self {
        let config = HarnessConfig {
            max_global_agents: quotas.max_global_agents,
            max_global_commands: quotas.max_global_commands,
            max_global_small_commands: quotas.max_global_small_commands,
            max_disk_bytes: quotas.max_disk_bytes,
            max_session_tokens: quotas.max_session_tokens,
            max_session_cost_micros: quotas.max_session_cost_micros,
            ..HarnessConfig::default()
        };
        Self::with_config(data_dir, config)
    }

    /// Creates a new supervisor configured directly from trusted `config`,
    /// which shares nothing with another one.
    #[must_use]
    pub fn with_config(data_dir: impl Into<PathBuf>, config: HarnessConfig) -> Self {
        let data_dir = data_dir.into();
        let shared = SharedDir::new(&data_dir);
        Self::with_shared(data_dir, shared, config)
    }

    /// Like [`Self::with_config`], for one project of several: `data_dir` is
    /// its own, and `shared` is that of the services of all projects
    /// (decision `0081`).
    #[must_use]
    pub fn with_shared(data_dir: PathBuf, shared: SharedDir, config: HarnessConfig) -> Self {
        let initial_quotas = config.global_quotas();
        let disk = DiskUse::new(&shared, &data_dir);
        let quotas = QuotaEnforcer::new(initial_quotas, &shared, disk);
        let collective = CollectiveStore::new(data_dir);
        let state = SupervisorState {
            registry: TaskRepoRegistry::new(),
        };
        let agents = AgentTable::default();
        let areas = ProjectAreas::new(collective.data_dir());
        let team_files = TeamFiles::new(collective.data_dir(), config.saved_chats_days);
        Self {
            life: Lifetime::new(Arc::clone(agents.changes())),
            config_file: None,
            plan_changes: Arc::default(),
            goals: Goals::new(Arc::clone(agents.changes()), team_files, areas),
            allowed: AllowedCommands::new(collective.data_dir()),
            requests: AccessRequests::default(),
            chats: Chats::new(collective.data_dir()),
            project_chats: ProjectChats::default(),
            organizing: Organizing::default(),
            memories: ProjectMemories::new(collective.data_dir()),
            models: Models::new(&shared),
            limits: Limits::of(&shared),
            notices: Notices::of(&shared),
            // Each project asks for itself, so a yes to pay never counts in another.
            plans: PlanLimits::new(collective.data_dir()),
            last_plans: LastPlans::default(),
            repo_cache: RepoRootCache::default(),
            shared,
            collective,
            config,
            initial_quotas,
            quotas: Arc::new(quotas),
            state: Arc::new(Mutex::new(state)),
            agents,
            own_program: std::env::current_exe().ok(),
            sidecars_dir: default_sidecars_dir(),
            cartography: CartographyState::default(),
            explains: PendingExplains::default(),
            proven: Proven::default(),
            signing_in: Arc::default(),
            help: HelpStore::default(),
            pull_wishes: PullWishes::default(),
        }
    }

    /// Uses `own_program` as this program, for what sandboxes run of it
    /// (default: the executable of this process).
    #[must_use]
    pub fn with_own_program(mut self, own_program: PathBuf) -> Self {
        self.own_program = Some(own_program);
        self
    }

    /// Tells in `daemon/status` when `file`, where the configuration came
    /// from, says something else.
    #[must_use]
    pub fn with_config_file(mut self, file: PathBuf) -> Self {
        self.config_file = Some(file);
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
    pub fn quota_snapshot(&self) -> QuotaSnapshot {
        self.quotas.snapshot()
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

    fn dispatch(
        &self,
        method: &str,
        mut params: Value,
        peer: Option<&mut dyn PeerAsk>,
    ) -> RpcResult {
        self.note_use(method);
        match method {
            "daemon/retire" => self.handle_retire(params),
            "daemon/stop" => Ok(self.handle_stop()),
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
            "worktree/new" => self.handle_worktree_new(params),
            "worktree/list" => self.handle_worktree_list(params),
            "worktree/get" => self.handle_worktree_get(params),
            "worktree/checkpoint" => self.handle_worktree_checkpoint(params),
            "worktree/remove" => self.handle_worktree_remove(params),
            "worktree/prune_finished" => self.handle_prune_finished(params),
            "review/prepare" => self.handle_review_prepare(params),
            "review/join" => self.handle_review_join(params),
            "review/proofs" => self.handle_review_proofs(params),
            "review/proofs_stop" => self.handle_proofs_stop(params),
            "review/mutants" => self.handle_review_mutants(params),
            "review/prove" => self.handle_review_prove(params),
            "review/search_plan" => self.handle_search_plan(params),
            "review/search" => self.handle_search(params),
            "review/explain" => self.handle_review_explain(params),
            "review/secrets" => self.handle_review_secrets(params),
            "review/words" => self.handle_review_words(params),
            "review/explain_cancel" => self.handle_review_explain_cancel(&params),
            "agent/start" => self.handle_agent_start(params),
            "agent/prompt" => {
                self.help.take(&mut params);
                self.handle_agent_prompt(params, peer)
            }
            "agent/cancel" => self.handle_agent_cancel(params),
            "agent/stop" => self.handle_agent_stop(params),
            "agent/accepted" => self.handle_agent_accepted(params),
            "agent/allow" => self.handle_agent_allow(params),
            "agent/list" => Ok(self.handle_agent_list(&params)),
            "agent/model" => self.handle_agent_model(params),
            "model/list" => Ok(self.handle_model_ask(&params)),
            "model/set" => self.handle_model_set(params),
            _ if method.starts_with(SIGN_IN_METHODS) => self.dispatch_sign_in(method, params, peer),
            "plan/left" => Ok(self.handle_plan_left()),
            "plan/answer" => self.handle_plan_answer(params),
            "memory/waiting" => self.handle_memory_waiting(params),
            "memory/notes" => self.handle_memory_notes(params),
            "memory/change" => self.handle_memory_change(params),
            "memory/forget" => self.handle_memory_forget(params),
            "memory/answer" => self.handle_memory_answer(params),
            "stats/list" => self.handle_stats_list(params),
            "limit/list" => self.handle_limit_list(params),
            "notice/list" => self.handle_notice_list(),
            "notice/set" => self.handle_notice_set(params),
            "limit/set" => self.handle_limit_set(params),
            _ if method.starts_with(CHAT_METHODS) => self.dispatch_chat(method, params),
            _ if method.starts_with(PROJECT_CHAT_METHODS) => {
                self.dispatch_project_chat(method, params)
            }
            _ if method.starts_with(TURN_METHODS) => self.dispatch_turn(method, params, peer),
            _ if method.starts_with(TEAM_METHODS) => self.dispatch_team(method, params),
            _ if method.starts_with(ACCESS_METHODS) => self.dispatch_access(method, params),
            _ if method.starts_with(CODE_METHODS) => self.dispatch_code(method, params),
            _ if method.starts_with(ROADMAP_METHODS) => self.dispatch_roadmap(method, params),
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
        let quota_snapshot = self.quota_snapshot();
        let state = self.lock_state()?;
        let mut status = json!({
            "version": env!("CARGO_PKG_VERSION"),
            "dataDir": self.collective.data_dir(),
            "sharedDir": self.shared.path(),
            "writePolicy": self.config.write_policy,
            "onQuotaExhausted": self.config.on_quota_exhausted,
            "capsules": capsules,
            "quotas": quota_snapshot.limits,
            "quotaSnapshot": quota_snapshot,
            "tasks": state.registry.list_tasks().len(),
            "repos": state.registry.list_repos().len(),
            "sharedRepos": state.registry.shared_repos().len(),
        });
        drop(state);
        self.add_life(&mut status);
        Ok(status)
    }
}

pub(crate) fn parse_params<T: for<'de> Deserialize<'de>>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|e| (INVALID_PARAMS, e.to_string()))
}

pub(crate) fn map_quota_error(err: QuotaError) -> RpcError {
    match err {
        QuotaError::AgentsExhausted { .. }
        | QuotaError::NoRoomForCommands { .. }
        | QuotaError::CommandsExhausted { .. }
        | QuotaError::Busy(_) => (NOT_NOW, err.to_string()),
        QuotaError::UnknownLease(_) => (INVALID_PARAMS, err.to_string()),
        other => (QUOTA_EXHAUSTED, other.to_string()),
    }
}

pub(crate) fn err_code<E: std::fmt::Display>(code: i64) -> impl FnOnce(E) -> RpcError {
    move |err| (code, err.to_string())
}

#[path = "supervisor_end.rs"]
pub(crate) mod end;
#[path = "supervisor_leases.rs"]
pub(crate) mod leases;
#[path = "supervisor_limits.rs"]
mod limits;
#[path = "supervisor_notices.rs"]
mod notices;
#[path = "supervisor_tasks.rs"]
mod tasks;

#[cfg(test)]
#[path = "supervisor_tests.rs"]
mod tests;
