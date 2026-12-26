//! Running agents: each one is a backend process in Zone A, in its own git
//! worktree, behind its own egress proxy (harness ADR `0003`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ruvi_harness_sandbox::{CanaryRegistry, EgressProxyServer, RunStop, StubGuard};
use serde::Serialize;

use crate::agent_accepted::AcceptedCode;
use crate::agent_activity::{
    Activity, AgentState, Changes, Doing, PROXY_KILLED_REASON, SESSION_BUDGET_REASON,
};
use crate::agent_chat_read::MarkedMessages;
use crate::agent_diagnostics::EditorDiagnostics;
use crate::agent_mcp::AgentMcpServer;
use crate::agent_shell_cargo::TurnMode;
use crate::agent_stats::AgentStats;
use crate::agent_stop::{SharedBackend, end_backend};
use crate::agent_turn_asks::TurnAsks;
pub(crate) use crate::agents_launch::harness_mcp_servers;
pub use crate::agents_launch::{LaunchError, LaunchInputs, launch};
use crate::backend::CancelHandle;
use crate::chats::{ChatKey, Hold};
use crate::spend::AgentSpend;
use crate::supervisor_models::RunningModel;
use crate::worktrees::AgentGit;

/// Directory under the daemon data dir holding one directory per agent.
pub const AGENTS_DIR: &str = "agents";
/// File receiving the agent process's stderr.
pub const AGENT_LOG: &str = "agent.log";

/// What an agent is, as `agent/start` reports it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInfo {
    /// Agent id (its worktree id).
    pub id: String,
    /// Backend id from config.
    pub backend: String,
    /// Repository the agent works on.
    pub repo_root: PathBuf,
    /// The agent's worktree.
    pub worktree: PathBuf,
    /// The worktree's branch.
    pub branch: String,
    /// Provider session id.
    pub session_id: String,
    /// The agent's stderr log.
    pub log: PathBuf,
}

/// An agent in `agent/list`, with what it does now.
#[derive(Clone, Debug, Serialize)]
pub struct ListedAgent {
    /// What the agent is.
    #[serde(flatten)]
    pub info: AgentInfo,
    /// The model of its next turn, or `None` for the one it uses by itself.
    pub model: Option<String>,
    /// What it does.
    #[serde(flatten)]
    pub doing: Doing,
}

/// Processes and files that live as long as the agent.
pub(crate) struct ZoneResources {
    pub(crate) proxy: EgressProxyServer,
    pub(crate) mcp: AgentMcpServer,
    pub(crate) _guard: StubGuard,
    pub(crate) agent_dir: PathBuf,
    /// Dropped last, once nothing uses the agent's memory.
    pub(crate) _hold: Arc<Hold>,
}

/// One running agent.
pub struct AgentSlot {
    /// What the agent is.
    pub info: AgentInfo,
    /// The git directory the agent sees.
    pub git: AgentGit,
    /// The backend, locked for the whole of a turn.
    pub backend: SharedBackend,
    /// Cancels the turn in flight without the backend lock.
    pub cancel: CancelHandle,
    /// Quota lease held while the agent runs.
    pub lease_id: u64,
    /// How long a tool-permission ask waits before it counts as a no.
    pub permission_timeout: Duration,
    /// The current turn's execution mode, read by the agent's MCP tools.
    pub turn_mode: Arc<TurnMode>,
    /// Where the agent's MCP tools ask the user of the current turn.
    pub asks: Arc<TurnAsks>,
    /// Ends the commands that run for the agent.
    pub commands: RunStop,
    /// The editor diagnostics of the current turn, read by `lsp_diagnostics`.
    pub editor_diagnostics: Arc<EditorDiagnostics>,
    /// The messages the current turn replies to, read by `chat_read`.
    pub marked: Arc<MarkedMessages>,
    /// The code the user accepted that waits for the agent's next step.
    pub accepted: Arc<AcceptedCode>,
    /// The task's flight recorder.
    pub stats: Arc<AgentStats>,
    /// What the agent does now.
    pub activity: Activity,
    /// Its saved chat.
    pub chat: ChatKey,
    /// Secrets and canaries the agent's proxy watches for.
    pub secrets: Arc<CanaryRegistry>,
    /// Set once the agent is told to stop: no turn starts after that.
    pub(crate) stopped: AtomicBool,
    pub(crate) turns: AtomicU64,
    pub(crate) spend: Mutex<AgentSpend>,
    pub(crate) model: Mutex<RunningModel>,
    pub(crate) resources: Mutex<Option<ZoneResources>>,
}

impl AgentSlot {
    /// What this agent has spent, against its own cap.
    pub fn spend(&self) -> std::sync::MutexGuard<'_, AgentSpend> {
        self.spend.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The model this agent runs, and the one it runs next.
    pub(crate) fn model(&self) -> std::sync::MutexGuard<'_, RunningModel> {
        self.model.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Numbers the agent's turns from 1.
    pub fn next_turn(&self) -> u64 {
        self.turns.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// `true` once the proxy's canary kill-switch tripped for this agent.
    pub fn proxy_killed(&self) -> bool {
        self.resources
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|r| r.proxy.is_killed())
    }

    /// Marks this agent's activity as blocked when the proxy kill-switch,
    /// per-agent spend cap, or global session budget stops further turns.
    pub fn sync_blocked(&self, session_budget_exceeded: bool) {
        let reason = if self.proxy_killed() {
            Some(PROXY_KILLED_REASON)
        } else if let Some(reason) = self.spend().blocked_reason() {
            Some(reason)
        } else if session_budget_exceeded {
            Some(SESSION_BUDGET_REASON)
        } else {
            None
        };
        if let Some(reason) = reason {
            self.activity.block(reason);
        }
    }

    /// `true` once [`Self::stop`] was called.
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// Ends the backend, the proxy and the mount stubs, and removes the
    /// agent's directory. The worktree and the saved chat stay. The agent's
    /// commands are killed; a turn in flight gets a moment to end by itself, then its process is killed.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.asks.stop();
        self.commands.stop();
        end_backend(&self.backend, &self.cancel);
        let taken = self
            .resources
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut res) = taken {
            res.proxy.shutdown();
            res.mcp.shutdown();
            let _ = fs::remove_dir_all(&res.agent_dir);
        }
    }
}

/// Agents keyed by `(repository root, agent id)`.
type AgentMap = BTreeMap<(PathBuf, String), Arc<AgentSlot>>;

/// Running agents keyed by `(repository root, agent id)`.
#[derive(Clone, Default)]
pub struct AgentTable {
    agents: Arc<Mutex<AgentMap>>,
    changes: Arc<Changes>,
}

impl std::fmt::Debug for AgentTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentTable")
            .field("agents", &self.lock().len())
            .finish()
    }
}

impl AgentTable {
    fn lock(&self) -> std::sync::MutexGuard<'_, AgentMap> {
        self.agents.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a started agent.
    pub fn insert(&self, slot: AgentSlot) -> Arc<AgentSlot> {
        let slot = Arc::new(slot);
        let key = (slot.info.repo_root.clone(), slot.info.id.clone());
        self.lock().insert(key, Arc::clone(&slot));
        self.changes.tell();
        slot
    }

    /// The agent `id` on `repo_root`.
    #[must_use]
    pub fn get(&self, repo_root: &Path, id: &str) -> Option<Arc<AgentSlot>> {
        self.lock()
            .get(&(repo_root.to_path_buf(), id.to_owned()))
            .cloned()
    }

    /// The other agents on `repo_root` than `id`.
    #[must_use]
    pub fn others(&self, repo_root: &Path, id: &str) -> Vec<Arc<AgentSlot>> {
        let agents = self.lock();
        let others = agents
            .iter()
            .filter(|((root, other), _)| root == repo_root && other != id);
        others.map(|(_, slot)| Arc::clone(slot)).collect()
    }

    /// Takes the agent `id` on `repo_root` out of the table.
    #[must_use]
    pub fn remove(&self, repo_root: &Path, id: &str) -> Option<Arc<AgentSlot>> {
        let removed = self
            .lock()
            .remove(&(repo_root.to_path_buf(), id.to_owned()));
        self.changes.tell();
        removed
    }

    /// Counts what changes in the agents and what they do.
    #[must_use]
    pub const fn changes(&self) -> &Arc<Changes> {
        &self.changes
    }

    /// Every running agent.
    #[must_use]
    pub fn list(&self) -> Vec<ListedAgent> {
        self.list_with_session_budget(false)
    }

    /// Every running agent, marking idle agents as blocked when
    /// `session_budget_exceeded` is `true`.
    #[must_use]
    pub fn list_with_session_budget(&self, session_budget_exceeded: bool) -> Vec<ListedAgent> {
        let listed = |slot: &Arc<AgentSlot>| {
            let mut doing = slot.activity.doing();
            if doing.state != AgentState::Blocked {
                if slot.proxy_killed() {
                    doing.state = AgentState::Blocked;
                    doing.now = Some(PROXY_KILLED_REASON.to_owned());
                } else if let Some(reason) = slot.spend().blocked_reason() {
                    doing.state = AgentState::Blocked;
                    doing.now = Some(reason.to_owned());
                } else if session_budget_exceeded && doing.state == AgentState::Idle {
                    doing.state = AgentState::Blocked;
                    doing.now = Some(SESSION_BUDGET_REASON.to_owned());
                }
            }
            ListedAgent {
                info: slot.info.clone(),
                model: slot.model().next.clone(),
                doing,
            }
        };
        self.lock().values().map(listed).collect()
    }
}
