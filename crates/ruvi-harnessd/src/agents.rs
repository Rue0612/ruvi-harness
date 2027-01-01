//! Running agents: each one is a backend process in Zone A, in its own git
//! worktree, behind its own egress proxy (harness ADR `0003`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ruvi_harness_sandbox::{CanaryRegistry, EgressProxyServer, RunStop, StubGuard};
use serde::Serialize;

use crate::agent_accepted::AcceptedCode;
use crate::agent_activity::{Activity, Changes, Doing};
use crate::agent_chat_read::MarkedMessages;
use crate::agent_diagnostics::EditorDiagnostics;
use crate::agent_mcp::AgentMcpServer;
use crate::agent_memory_search::AgentNotes;
use crate::agent_shell_cargo::TurnMode;
use crate::agent_stats::AgentStats;
use crate::agent_stop::{SharedBackend, end_backend};
use crate::agent_turn_asks::TurnAsks;
pub use crate::agents_launch::{LaunchError, LaunchInputs, launch};
use crate::backend::mcp_server::McpServerSpec;
use crate::backend::{BackendKind, CancelHandle};
use crate::chats::{ChatKey, Hold};
use crate::sign_in::Renewal;
use crate::spend::AgentSpend;
use crate::supervisor_models::RunningModel;
use crate::worktrees::closed::delete;
use crate::worktrees::{AgentGit, AgentLock};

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
    /// Provider session id it started with; `AgentSlot::session` is the one
    /// it has now.
    pub session_id: String,
    /// The agent's stderr log.
    pub log: PathBuf,
}

/// An agent in `agent/list`, with what it does now.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedAgent {
    /// What the agent is.
    #[serde(flatten)]
    pub info: AgentInfo,
    /// The model of its next turn, or `None` for the one it uses by itself.
    pub model: Option<String>,
    /// Whether the agent's backend accepts image attachments.
    pub supports_images: bool,
    /// The id of the plan's task it works on.
    pub plan_task: Option<String>,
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
    /// Renews the login while the agent runs.
    pub(crate) _renewal: Option<Renewal>,
    /// Dropped last, once nothing uses the agent's memory.
    pub(crate) _claim: Arc<Claim>,
}

/// What nobody else may use while the agent runs.
#[derive(Debug)]
pub struct Claim {
    /// Its worktree. Dropped before the chat, so whoever takes that next
    /// finds no lock.
    pub(crate) _worktree: Option<AgentLock>,
    /// Its chat.
    pub chat: Hold,
}

impl Claim {
    /// Of an agent that has no worktree.
    #[cfg(test)]
    pub(crate) const fn of_chat(chat: Hold) -> Self {
        Self {
            _worktree: None,
            chat,
        }
    }
}

/// One running agent.
pub struct AgentSlot {
    /// What the agent is.
    pub info: AgentInfo,
    /// What kind of backend runs this agent.
    pub kind: BackendKind,
    /// Where copies of the images sent to the agent go; `None` when its
    /// backend takes none.
    pub images_dir: Option<PathBuf>,
    /// The git directory the agent sees.
    pub git: AgentGit,
    /// The backend, locked for the whole of a turn.
    pub backend: SharedBackend,
    /// Cancels the turn in flight without the backend lock.
    pub cancel: CancelHandle,
    /// The MCP servers that each of its sessions gets.
    pub mcp_servers: Vec<McpServerSpec>,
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
    /// What the agent reads of the project's memory, when it is on.
    pub notes: Option<Arc<AgentNotes>>,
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
    /// The id of the plan's task it works on, as its chat keeps it.
    pub(crate) plan_task: Mutex<Option<String>>,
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

    /// The id of the plan's task it works on.
    pub(crate) fn plan_task(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.plan_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The provider's session that its turns run in.
    pub(crate) fn session(&self) -> String {
        self.cancel.session()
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
            if let Err(err) = delete(&res.agent_dir) {
                let dir = res.agent_dir.display();
                eprintln!("ruvi-harnessd: the agent's directory {dir} is not removed: {err}");
            }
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
        let listed = |slot: &Arc<AgentSlot>| ListedAgent {
            info: AgentInfo {
                session_id: slot.session(),
                ..slot.info.clone()
            },
            model: slot.model().next.clone(),
            supports_images: slot.images_dir.is_some(),
            plan_task: slot.plan_task().clone(),
            doing: slot.activity.doing(),
        };
        self.lock().values().map(listed).collect()
    }
}
