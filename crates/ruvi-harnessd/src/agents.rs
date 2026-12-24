//! Running agents: each one is a backend process in Zone A, in its own git
//! worktree, behind its own egress proxy (harness ADR `0003`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ruvi_harness_sandbox::{CanaryRegistry, EgressProxyServer, StubGuard};
use serde::Serialize;

use crate::agent_chat_read::MarkedMessages;
use crate::agent_diagnostics::EditorDiagnostics;
use crate::agent_mcp::AgentMcpServer;
use crate::agent_shell_cargo::TurnMode;
use crate::agent_stats::AgentStats;
use crate::agent_turn_asks::TurnAsks;
pub use crate::agents_launch::{LaunchError, LaunchInputs, launch};
use crate::backend::{AgentBackend, CancelHandle};
use crate::spend::AgentSpend;
use crate::worktrees::AgentGit;

/// Directory under the daemon data dir holding one directory per agent.
pub const AGENTS_DIR: &str = "agents";
/// File receiving the agent process's stderr.
pub const AGENT_LOG: &str = "agent.log";

/// What `agent/list` and `agent/start` report about an agent.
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

/// Processes and files that live as long as the agent.
pub(crate) struct ZoneResources {
    pub(crate) proxy: EgressProxyServer,
    pub(crate) mcp: AgentMcpServer,
    pub(crate) _guard: StubGuard,
    pub(crate) agent_dir: PathBuf,
}

/// One running agent.
pub struct AgentSlot {
    /// What the agent is.
    pub info: AgentInfo,
    /// The git directory the agent sees.
    pub git: AgentGit,
    /// The backend, locked for the whole of a turn.
    pub backend: Mutex<Box<dyn AgentBackend + Send>>,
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
    /// The editor diagnostics of the current turn, read by `lsp_diagnostics`.
    pub editor_diagnostics: Arc<EditorDiagnostics>,
    /// The messages the current turn replies to, read by `chat_read`.
    pub marked: Arc<MarkedMessages>,
    /// The task's flight recorder.
    pub stats: Arc<AgentStats>,
    /// Secrets and canaries the agent's proxy watches for.
    pub secrets: Arc<CanaryRegistry>,
    pub(crate) turns: AtomicU64,
    pub(crate) spend: Mutex<AgentSpend>,
    pub(crate) resources: Mutex<Option<ZoneResources>>,
}

impl AgentSlot {
    /// What this agent has spent, against its own cap.
    pub fn spend(&self) -> std::sync::MutexGuard<'_, AgentSpend> {
        self.spend.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// Ends the backend, the proxy and the mount stubs, and removes the
    /// agent's directory. The worktree stays.
    pub fn stop(&self) {
        let _ = self.cancel.send();
        let _ = self
            .backend
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .shutdown();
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
pub struct AgentTable(Arc<Mutex<AgentMap>>);

impl std::fmt::Debug for AgentTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentTable")
            .field("agents", &self.lock().len())
            .finish()
    }
}

impl AgentTable {
    fn lock(&self) -> std::sync::MutexGuard<'_, AgentMap> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a started agent.
    pub fn insert(&self, slot: AgentSlot) -> Arc<AgentSlot> {
        let slot = Arc::new(slot);
        let key = (slot.info.repo_root.clone(), slot.info.id.clone());
        self.lock().insert(key, Arc::clone(&slot));
        slot
    }

    /// The agent `id` on `repo_root`.
    #[must_use]
    pub fn get(&self, repo_root: &Path, id: &str) -> Option<Arc<AgentSlot>> {
        self.lock()
            .get(&(repo_root.to_path_buf(), id.to_owned()))
            .cloned()
    }

    /// Takes the agent `id` on `repo_root` out of the table.
    #[must_use]
    pub fn remove(&self, repo_root: &Path, id: &str) -> Option<Arc<AgentSlot>> {
        self.lock()
            .remove(&(repo_root.to_path_buf(), id.to_owned()))
    }

    /// Every running agent.
    #[must_use]
    pub fn list(&self) -> Vec<AgentInfo> {
        self.lock().values().map(|s| s.info.clone()).collect()
    }
}
