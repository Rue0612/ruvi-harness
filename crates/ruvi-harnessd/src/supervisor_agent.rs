//! `agent/*` JSON-RPC handlers on [`Supervisor`]: start an agent from a
//! `[plugin.ruvi-harness.config.agents.<id>]` table in Zone A, send it prompts, cancel a
//! turn and stop it (harness ADRs `0003` and `0006`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use ruvi_harness_sandbox::ExecutionMode;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_chat_read::MarkedMessage;
use crate::agent_confirm::ConfirmContext;
use crate::agent_images;
use crate::agent_output::TurnRelay;
use crate::agent_stats::Recorded;
use crate::agent_stop::cancel_turn;
use crate::agents::AgentSlot;
use crate::backend::{AgentBackend, PromptRequest, TurnReport};
use crate::peer::PeerAsk;
use crate::spend::Metered;
use crate::supervisor::end::restarting;
use crate::supervisor::leases::TurnOutcome;
use crate::supervisor::{
    AGENT_ERROR, CANCELLED, INVALID_PARAMS, QUOTA_EXHAUSTED, RpcError, RpcResult, Supervisor,
    WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_images::copies_of;
use crate::supervisor_project_chat::is_project_chat;
use crate::worktrees::WorktreeStore;

/// Stop reason of a turn ended by `agent/cancel`, in both protocols.
pub(crate) const STOP_CANCELLED: &str = "cancelled";

/// Longest `agent/list` waits for a change. A client that left meanwhile
/// holds its connection until then.
const LIST_WAIT: Duration = Duration::from_secs(30);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentIdParams {
    pub(crate) repo_path: PathBuf,
    pub(crate) id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentPromptParams {
    pub(crate) repo_path: PathBuf,
    pub(crate) id: String,
    pub(crate) prompt: String,
    #[serde(default, with = "crate::optional_mode")]
    pub(crate) mode: Option<ExecutionMode>,
    /// Ask the client with `agent/confirm` when a tool needs permission
    /// (harness ADR `0004`); without it every such tool is denied.
    #[serde(default)]
    pub(crate) confirm: bool,
    /// Keep the turn for `turn/watch` until the client says with
    /// `turn/saved` that its blocks are saved (decision 0077).
    #[serde(default)]
    pub(crate) keep: bool,
    /// Set to drop the prompt if it is still waiting for the turn before it.
    #[serde(skip)]
    pub(crate) cancelled: Option<Arc<AtomicBool>>,
    /// The editor's `editor/diagnostics` entries, read by the client when it
    /// sent this prompt; the worktree's part is what `lsp_diagnostics` shows
    /// for the turn. Missing means none this turn.
    #[serde(default)]
    pub(crate) diagnostics: Option<Value>,
    /// The chat messages this prompt replies to: all `chat_read` shows for
    /// the turn.
    #[serde(default)]
    pub(crate) marked: Vec<MarkedMessage>,
    /// Image files the user sends with the message.
    #[serde(default)]
    pub(crate) images: Vec<PathBuf>,
}

impl Supervisor {
    pub(crate) fn handle_agent_prompt(
        &self,
        params: Value,
        peer: Option<&mut dyn PeerAsk>,
    ) -> RpcResult {
        let req: AgentPromptParams = parse_params(params)?;
        if is_project_chat(&req.id) {
            return self.answer_in_project_chat(req, peer);
        }
        let slot = self.agent_slot(&req.repo_path, &req.id)?;
        if req.keep {
            self.prompt_kept(&slot, req, peer)
        } else {
            self.prompt(&slot, req, peer)
        }
    }

    /// Runs one turn, unless a spend cap refuses it, and returns its report,
    /// spend summary, and any quota problems.
    pub(crate) fn run_turn(
        &self,
        slot: &AgentSlot,
        req: AgentPromptParams,
        peer: Option<&mut dyn PeerAsk>,
    ) -> Result<TurnOutcome, RpcError> {
        let mode = req.mode.unwrap_or(ExecutionMode::Build);
        let ctx = ConfirmContext {
            info: &slot.info,
            mode,
            timeout: slot.permission_timeout,
            activity: &slot.activity,
        };
        let mut backend = slot
            .backend
            .lock()
            .map_err(|_| (AGENT_ERROR, format!("agent `{}` crashed", req.id)))?;
        // From here on, a cancel is for this turn.
        let _starting = slot.cancel.turn_starts();
        // A prompt queued behind the last turn must not start the agent again.
        if slot.is_stopped() {
            return Err(stopped_agent(&req.id));
        }
        if slot.proxy_killed() {
            return Err(killed_agent(&req.id));
        }
        if !self.life.takes_turns() {
            return Err(restarting());
        }
        if req
            .cancelled
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Acquire))
        {
            return Err((CANCELLED, "cancelled before its turn started".to_owned()));
        }
        // Under the lock, so a queued prompt sees what the turns before it
        // spent.
        self.check_session_budgets()?;
        if let Some(refusal) = slot.spend().refusal() {
            return Err((QUOTA_EXHAUSTED, refusal));
        }
        let paid = match self.may_start(slot) {
            Ok(paid) => paid,
            Err(plan_is_out) => return Ok(*plan_is_out),
        };
        // Before anything of the turn changes, so a refused image only
        // refuses this message.
        let images = copies_of(slot, &req.images)?;
        let accepted = slot.accepted.before_turn();
        self.make_ready(slot, &mut **backend)?;
        let news = accepted.into_iter().chain(self.access_news(slot));
        // Under the lock, so a queued prompt cannot replace them mid-turn.
        slot.editor_diagnostics.replace(req.diagnostics.as_ref());
        slot.marked.replace(req.marked);
        // Under the lock too, so a prompt queued behind this turn cannot
        // change what this turn's tools may do. Declared after `backend`, so
        // it drops first: Plan again before the next turn takes the lock.
        let _mode = slot.turn_mode.for_turn(mode);
        // Numbered under the lock, so numbers follow the order turns run.
        let _working = slot.activity.turn(&req.prompt);
        self.chat_goes_on(slot);
        let message = self.with_notes(slot, req.prompt);
        let turn = slot.next_turn();
        slot.stats.set_turn(turn);
        let relay = TurnRelay::new(ctx, turn, peer, req.confirm);
        let relay = Mutex::new(relay);
        let metered = Metered::new(&relay, |amount| {
            // A tripped global cap is reported once the turn ends.
            let _ = self.record_usage(amount);
        });
        let mut recorded = Recorded::new(metered, &slot.info.id, turn);
        let prompt = PromptRequest {
            session_id: slot.info.session_id.clone(),
            prompt: news.chain([message]).collect::<Vec<_>>().join("\n"),
            mode,
            images,
            extra_usage: paid.agreed(),
        };
        let before = self.images_of(slot);
        // The agent's tools ask from their own threads while the turn runs.
        let result = thread::scope(|scope| {
            let (_open, incoming) = slot.asks.open();
            let relay = &relay;
            let choose = |question: &_| {
                relay
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .choose(question)
            };
            scope.spawn(move || incoming.answer_with(choose));
            backend.send_prompt_hooked(&prompt, &mut recorded)
        });
        // Recorded whatever happened, so a failed turn still counts.
        slot.stats.record(recorded.records());
        self.keep_capsule(slot, result.as_ref().ok());
        let usage = recorded.hooks().usage();
        let ended_normally = result.as_ref().is_ok_and(ended_normally);
        let agent_problem = slot.spend().record(&usage, ended_normally);
        let report = result.map_err(|err| {
            if slot.is_stopped() {
                stopped_agent(&slot.info.id)
            } else if slot.proxy_killed() {
                killed_agent(&slot.info.id)
            } else {
                self.turn_error(&slot.info.backend, &err)
            }
        })?;
        let quota_problem = self.turn_quota_problem(agent_problem);
        let plan_is_out = self.note_plan(&slot.info.backend, &report, &paid);
        Ok(TurnOutcome {
            images: agent_images::made(&before, self.images_of(slot)),
            report,
            usage,
            quota_problem,
            plan_is_out,
        })
    }

    /// Gives the agent the model chosen for it, and shows it the checkpoints
    /// made since its last turn.
    fn make_ready(&self, slot: &AgentSlot, backend: &mut dyn AgentBackend) -> Result<(), RpcError> {
        self.switch_model(slot, backend)?;
        let info = &slot.info;
        WorktreeStore::open(&info.repo_root, self.collective.data_dir())
            .and_then(|store| store.sync_agent_git(&info.worktree, &info.branch, &slot.git))
            .map_err(err_code(WORKTREE_ERROR))
    }

    pub(crate) fn handle_agent_cancel(&self, params: Value) -> RpcResult {
        let req: AgentIdParams = parse_params(params)?;
        if is_project_chat(&req.id) {
            let cancelled = self.project_chats.cancel(&self.chat_key(&req)?);
            cancelled.map_err(err_code(AGENT_ERROR))?;
            return Ok(json!({ "cancelled": req.id }));
        }
        let slot = self.agent_slot(&req.repo_path, &req.id)?;
        cancel_turn(&slot.cancel).map_err(err_code(AGENT_ERROR))?;
        Ok(json!({ "cancelled": req.id }))
    }

    pub(crate) fn handle_agent_stop(&self, params: Value) -> RpcResult {
        let req: AgentIdParams = parse_params(params)?;
        let root = self.repo_root_of(&req.repo_path)?;
        let slot = self
            .close_agent(&root, &req.id)
            .ok_or_else(|| unknown_agent(&req.id))?;
        Ok(json!({ "stopped": slot.info }))
    }

    /// Ends agent `id` of `root`, when it runs. Its worktree and chat stay.
    pub(crate) fn close_agent(&self, root: &Path, id: &str) -> Option<Arc<AgentSlot>> {
        let slot = self.end_agent(root, id)?;
        self.tidy_chat(&slot.chat);
        Some(slot)
    }

    /// Like [`Self::close_agent`], for a chat that goes on at once.
    pub(crate) fn end_agent(&self, root: &Path, id: &str) -> Option<Arc<AgentSlot>> {
        let slot = self.agents.remove(root, id)?;
        slot.stop();
        self.release_lease(slot.lease_id);
        Some(slot)
    }

    /// The running agents and what they do. With the `seen` of an earlier
    /// answer, waits up to [`LIST_WAIT`] for something else to tell.
    pub(crate) fn handle_agent_list(&self, params: &Value) -> Value {
        let changes = self.agents.changes();
        if let Some(seen) = params["seen"].as_u64() {
            changes.wait(seen, LIST_WAIT);
        }
        // Counted first: a change while listing is told again.
        let seen = changes.count();
        json!({
            "agents": self.agents.list(),
            "goals": self.list_goals(),
            "areas": self.goals.list_areas(),
            "plans": self.list_plans(),
            "access": self.list_access(),
            "seen": seen,
        })
    }

    pub(crate) fn agent_slot(
        &self,
        repo_path: &std::path::Path,
        id: &str,
    ) -> Result<std::sync::Arc<AgentSlot>, RpcError> {
        let root = self.repo_root_of(repo_path)?;
        self.agents.get(&root, id).ok_or_else(|| unknown_agent(id))
    }

    pub(crate) fn repo_root_of(&self, repo_path: &std::path::Path) -> Result<PathBuf, RpcError> {
        WorktreeStore::open(repo_path, self.collective.data_dir())
            .map(|store| store.repo_root().to_path_buf())
            .map_err(err_code(WORKTREE_ERROR))
    }
}

/// Whether the turn ran to its own end, so it should have reported its spend.
fn ended_normally(report: &TurnReport) -> bool {
    report.quota_exhausted.is_none() && report.stop_reason.as_deref() != Some(STOP_CANCELLED)
}

fn killed_agent(id: &str) -> RpcError {
    (
        AGENT_ERROR,
        format!("agent `{id}` was stopped by the egress kill-switch"),
    )
}

fn stopped_agent(id: &str) -> RpcError {
    (AGENT_ERROR, format!("agent `{id}` was stopped"))
}

fn unknown_agent(id: &str) -> RpcError {
    (INVALID_PARAMS, format!("no running agent `{id}`"))
}
