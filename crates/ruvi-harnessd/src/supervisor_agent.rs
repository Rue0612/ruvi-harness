//! `agent/*` JSON-RPC handlers on [`Supervisor`]: start an agent from a
//! `[plugin.ruvi-harness.config.agents.<id>]` table in Zone A, send it prompts, cancel a
//! turn and stop it (harness ADRs `0003` and `0006`).

use std::path::PathBuf;
use std::sync::Arc;

use collective::mcp::McpHandler;
use ruvi_harness_sandbox::ExecutionMode;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_confirm::ConfirmContext;
use crate::agent_mcp_service::AgentCapsuleTools;
use crate::agent_output::TurnRelay;
use crate::agents::{AGENTS_DIR, AgentSlot, LaunchInputs, launch};
use crate::backend::{AgentEvent, PromptRequest, TurnReport};
use crate::peer::PeerAsk;
use crate::spend::Metered;
use crate::supervisor::{
    AGENT_ERROR, INVALID_PARAMS, QUOTA_EXHAUSTED, RpcError, RpcResult, Supervisor, WORKTREE_ERROR,
    err_code, parse_params,
};
use crate::worktrees::{WorktreeStore, project_key};

/// Stop reason of a turn ended by `agent/cancel`, in both protocols.
const STOP_CANCELLED: &str = "cancelled";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentStartParams {
    repo_path: PathBuf,
    backend: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentIdParams {
    repo_path: PathBuf,
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentPromptParams {
    repo_path: PathBuf,
    id: String,
    prompt: String,
    #[serde(default, with = "optional_mode")]
    mode: Option<ExecutionMode>,
    /// Ask the client with `agent/confirm` when a tool needs permission
    /// (harness ADR `0004`); without it every such tool is denied.
    #[serde(default)]
    confirm: bool,
}

mod optional_mode {
    use ruvi_harness_sandbox::ExecutionMode;
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<ExecutionMode>, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Wrapped(#[serde(with = "crate::backend::execution_mode_serde")] ExecutionMode);
        Ok(Option::<Wrapped>::deserialize(deserializer)?.map(|Wrapped(mode)| mode))
    }
}

impl Supervisor {
    pub(crate) fn handle_agent_start(&self, params: Value) -> RpcResult {
        let req: AgentStartParams = parse_params(params)?;
        let entry = self
            .config
            .agents
            .get(&req.backend)
            .ok_or_else(|| (AGENT_ERROR, format!("no agent `{}` in config", req.backend)))?;
        let config = entry
            .resolve(&req.backend, &self.sidecars_dir)
            .map_err(err_code(AGENT_ERROR))?;
        let trampoline = self.trampoline.clone().ok_or_else(|| {
            (
                AGENT_ERROR,
                "cannot find the ruvi-harnessd executable".to_owned(),
            )
        })?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let lease_id = self.acquire_agent_lease(&req.backend)?;
        let worktree = match store.create(&req.backend) {
            Ok(worktree) => worktree,
            Err(err) => {
                self.release_lease(lease_id);
                return Err((WORKTREE_ERROR, err.to_string()));
            }
        };
        let agent_dir = self
            .collective
            .data_dir()
            .join(AGENTS_DIR)
            .join(project_key(store.repo_root()))
            .join(&worktree.id);
        let launched = launch(&LaunchInputs {
            backend_id: &req.backend,
            config: &config,
            worktree: &worktree,
            repo_root: store.repo_root(),
            git_common_dir: store.common_dir(),
            agent_dir: agent_dir.clone(),
            trampoline: &trampoline,
            lease_id,
            mcp_service: Arc::new(AgentCapsuleTools::new(McpHandler::new(
                self.collective.clone(),
            ))),
        });
        match launched {
            Ok((slot, capabilities)) => {
                let slot = self.agents.insert(slot);
                Ok(json!({ "agent": slot.info, "capabilities": capabilities }))
            }
            Err(err) => {
                self.release_lease(lease_id);
                let _ = store.remove(&worktree.id, true);
                let _ = std::fs::remove_dir_all(&agent_dir);
                Err((AGENT_ERROR, err.to_string()))
            }
        }
    }

    pub(crate) fn handle_agent_prompt(
        &self,
        params: Value,
        peer: Option<&mut dyn PeerAsk>,
    ) -> RpcResult {
        let req: AgentPromptParams = parse_params(params)?;
        let slot = self.agent_slot(&req.repo_path, &req.id)?;
        let (report, problem) = self.run_turn(&slot, req, peer)?;
        Ok(json!({
            "report": report,
            "text": turn_text(&report),
            "proxyKilled": slot.proxy_killed(),
            "quotaProblem": problem,
        }))
    }

    /// Runs one turn, unless a spend cap refuses it, and returns its report
    /// with what the user should be told about spend.
    fn run_turn(
        &self,
        slot: &AgentSlot,
        req: AgentPromptParams,
        peer: Option<&mut dyn PeerAsk>,
    ) -> Result<(TurnReport, Option<String>), RpcError> {
        let mode = req.mode.unwrap_or(ExecutionMode::Build);
        let ctx = ConfirmContext {
            info: &slot.info,
            mode,
            timeout: slot.permission_timeout,
        };
        let mut backend = slot
            .backend
            .lock()
            .map_err(|_| (AGENT_ERROR, format!("agent `{}` crashed", req.id)))?;
        // Under the lock, so a queued prompt sees what the turns before it
        // spent.
        self.check_session_budgets()?;
        if let Some(refusal) = slot.spend().refusal() {
            return Err((QUOTA_EXHAUSTED, refusal));
        }
        // Numbered under the lock, so numbers follow the order turns run.
        let relay = TurnRelay::new(ctx, slot.next_turn(), peer, req.confirm);
        let mut metered = Metered::new(relay, |tokens, cost| {
            // A tripped global cap is reported once the turn ends.
            let _ = self.record_usage(tokens, cost);
        });
        let result = backend.send_prompt_hooked(
            &PromptRequest {
                session_id: slot.info.session_id.clone(),
                prompt: req.prompt,
                mode,
            },
            &mut metered,
        );
        let ended_normally = result.as_ref().is_ok_and(ended_normally);
        let agent_problem = slot.spend().record(&metered.usage(), ended_normally);
        let report = result.map_err(err_code(AGENT_ERROR))?;
        let global_problem = self.check_session_budgets().err().map(|(_, msg)| msg);
        let problems: Vec<String> = agent_problem.into_iter().chain(global_problem).collect();
        let problem = (!problems.is_empty()).then(|| problems.join("; "));
        Ok((report, problem))
    }

    pub(crate) fn handle_agent_cancel(&self, params: Value) -> RpcResult {
        let req: AgentIdParams = parse_params(params)?;
        let slot = self.agent_slot(&req.repo_path, &req.id)?;
        slot.cancel.send().map_err(err_code(AGENT_ERROR))?;
        Ok(json!({ "cancelled": req.id }))
    }

    pub(crate) fn handle_agent_stop(&self, params: Value) -> RpcResult {
        let req: AgentIdParams = parse_params(params)?;
        let root = self.repo_root_of(&req.repo_path)?;
        let slot = self
            .agents
            .remove(&root, &req.id)
            .ok_or_else(|| unknown_agent(&req.id))?;
        slot.stop();
        self.release_lease(slot.lease_id);
        Ok(json!({ "stopped": slot.info }))
    }

    /// The configured agents, for completion: id and kind only, never the
    /// command, environment or credentials of an agent.
    pub(crate) fn handle_backend_list(&self) -> Value {
        let backends: Vec<Value> = self
            .config
            .agents
            .iter()
            .map(|(id, backend)| json!({ "id": id, "kind": backend.kind }))
            .collect();
        json!({ "backends": backends })
    }

    pub(crate) fn handle_agent_list(&self) -> Value {
        json!({ "agents": self.agents.list() })
    }

    fn agent_slot(
        &self,
        repo_path: &std::path::Path,
        id: &str,
    ) -> Result<std::sync::Arc<AgentSlot>, RpcError> {
        let root = self.repo_root_of(repo_path)?;
        self.agents.get(&root, id).ok_or_else(|| unknown_agent(id))
    }

    fn repo_root_of(&self, repo_path: &std::path::Path) -> Result<PathBuf, RpcError> {
        WorktreeStore::open(repo_path, self.collective.data_dir())
            .map(|store| store.repo_root().to_path_buf())
            .map_err(err_code(WORKTREE_ERROR))
    }
}

/// Whether the turn ran to its own end, so it should have reported its spend.
fn ended_normally(report: &TurnReport) -> bool {
    report.quota_exhausted.is_none() && report.stop_reason.as_deref() != Some(STOP_CANCELLED)
}

/// The assistant's text for one turn, joined from its text deltas.
fn turn_text(report: &TurnReport) -> String {
    report
        .events
        .iter()
        .filter_map(|ev| match ev {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn unknown_agent(id: &str) -> RpcError {
    (INVALID_PARAMS, format!("no running agent `{id}`"))
}
