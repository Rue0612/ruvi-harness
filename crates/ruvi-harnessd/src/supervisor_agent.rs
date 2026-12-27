//! `agent/*` JSON-RPC handlers on [`Supervisor`]: start an agent from a
//! `[plugin.ruvi-harness.config.agents.<id>]` table in Zone A, send it prompts, cancel a
//! turn and stop it (harness ADRs `0003` and `0006`).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use collective::mcp::McpHandler;
use ruvi_harness_sandbox::{
    Bubblewrap, DEFAULT_CONSOLE_TIMEOUT, ExecutionMode, RunStop, ZoneLauncher,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_accepted::AcceptedCode;
use crate::agent_chat_read::MarkedMessage;
use crate::agent_confirm::ConfirmContext;
use crate::agent_file_create::FileCreates;
use crate::agent_file_search::FileSearch;
use crate::agent_images;
use crate::agent_mcp_service::AgentCapsuleTools;
use crate::agent_output::TurnRelay;
use crate::agent_shell::{Shell, ZoneCShell};
use crate::agent_shell_cargo::{ShellCargo, TurnMode};
use crate::agent_shell_cargo_zone::ZoneCCargo;
use crate::agent_shell_git::{ShellGit, ZoneCGit};
use crate::agent_stats::Recorded;
use crate::agent_stop::cancel_turn;
use crate::agent_surgical::{SurgicalReads, ZoneCReader};
use crate::agent_surgical_edit::{SurgicalEdits, ZoneCWriter};
use crate::agent_surgical_map::SurgicalMap;
use crate::agent_turn_asks::TurnAsks;
use crate::agent_verify::{HASH_PROGRAM, Verifier, VerifyTools, ZoneCProgram};
use crate::agent_zone_c::{CommandConsole, CommandLeases, ZoneCCommand};
use crate::agents::AgentSlot;
use crate::backend::{AgentBackend, AgentEvent, PromptRequest, TurnHooks, TurnReport};
use crate::cartography::{IndexerSandbox, find_indexer};
use crate::git::Git;
use crate::peer::PeerAsk;
use crate::spend::Metered;
use crate::spend_format::TurnSpendSummary;
use crate::supervisor::end::restarting;
use crate::supervisor::leases::TurnOutcome;
use crate::supervisor::{
    AGENT_ERROR, CANCELLED, INVALID_PARAMS, QUOTA_EXHAUSTED, RpcError, RpcResult, Supervisor,
    WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_accepted::Delivery;
use crate::supervisor_images::copies_of;
use crate::supervisor_surgical_map::WorktreeMap;
use crate::worktrees::{AgentGit, AgentWorktree, WorktreeStore};

/// Directory under an agent's own directory holding its console commands'
/// private temporary directories.
const CONSOLE_DIR: &str = "console";
/// Directory under an agent's own directory used as its `CARGO_TARGET_DIR`.
const CARGO_TARGET_SUBDIR: &str = "target";
/// The daemon's search path, passed to Zone C.
const PATH_ENV: &str = "PATH";
/// The daemon's home, whose `.cargo` and `.rustup` Zone C may read.
const HOME_ENV: &str = "HOME";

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

/// Where an agent's console tools work.
pub(crate) struct ConsolePlace<'a> {
    /// The project.
    pub(crate) repo_root: &'a Path,
    /// The agent of the config.
    pub(crate) backend: &'a str,
    /// The agent's worktree.
    pub(crate) worktree: &'a AgentWorktree,
    /// The git directory its sandbox shows.
    pub(crate) git: &'a AgentGit,
    /// The daemon's own git over the worktree, which saves its files.
    pub(crate) own_git: Git,
    /// The agent's own directory.
    pub(crate) agent_dir: &'a Path,
    /// The daemon's executable.
    pub(crate) trampoline: &'a Path,
    /// Ends the commands when the agent is stopped.
    pub(crate) commands: RunStop,
}

impl CommandLeases for Supervisor {
    fn acquire(&self, task_id: &str) -> Result<u64, String> {
        self.acquire_command_lease(task_id).map_err(|(_, msg)| msg)
    }

    fn release(&self, lease_id: u64) {
        self.release_lease(lease_id);
    }
}

impl Supervisor {
    /// The console tools (`shell_cargo`, `shell_git`, `shell`, `verify`, and the
    /// surgical reads) of the agent
    /// in `worktree`: Zone C runs under this supervisor's console quota, cargo
    /// with the agent's own target dir; `verify` hashes and reads changed
    /// files with read-only programs in the same Zone C. With them comes what
    /// brings accepted code to the same files.
    pub(crate) fn console_tools(
        &self,
        place: ConsolePlace<'_>,
        turn_mode: &Arc<TurnMode>,
        asks: &Arc<TurnAsks>,
    ) -> (AgentCapsuleTools, AcceptedCode) {
        let ConsolePlace {
            repo_root,
            backend,
            worktree,
            git,
            own_git,
            agent_dir,
            trampoline,
            commands,
        } = place;
        let path_var = std::env::var_os(PATH_ENV);
        let indexer = indexer_sandbox(trampoline, path_var.as_deref());
        let zone = Arc::new(ZoneCCommand {
            launcher: ZoneLauncher::new(trampoline.to_path_buf(), path_var.as_deref()),
            leases: Arc::new(self.clone()),
            task_id: worktree.id.clone(),
            worktree: worktree.path.clone(),
            git: git.clone(),
            console_dir: agent_dir.join(CONSOLE_DIR),
            canary_env_file: Some(agent_dir.join(crate::agents_launch::CANARY_ENV_FILE)),
            path_var,
            seq: AtomicU64::new(0),
            stop: commands,
        });
        let cargo = ZoneCCargo {
            zone: Arc::clone(&zone),
            target_dir: agent_dir.join(CARGO_TARGET_SUBDIR),
            home: std::env::var_os(HOME_ENV).map(PathBuf::from),
            timeout: DEFAULT_CONSOLE_TIMEOUT,
            incremental: false,
        };
        let shell = Shell::new(
            Box::new(ZoneCShell(cargo.clone())),
            worktree.path.clone(),
            Arc::clone(turn_mode),
            Arc::clone(asks),
        );
        let hasher: Box<dyn CommandConsole> = Box::new(ZoneCProgram {
            zone: Arc::clone(&zone),
            program: HASH_PROGRAM,
        });
        let reader = Box::new(ZoneCReader {
            zone: Arc::clone(&zone),
        });
        let reads = Arc::new(SurgicalReads::in_zone(&zone, indexer.clone()));
        let edits = SurgicalEdits::new(
            Arc::clone(&reads),
            Box::new(ZoneCWriter {
                zone: Arc::clone(&zone),
            }),
            Arc::clone(turn_mode),
        );
        let search = FileSearch::in_zone(&zone);
        let delivery = Delivery::new(self.clone(), worktree.clone(), git.clone(), &zone, &reads);
        let creates = FileCreates::in_zone(&zone, &reads, own_git, turn_mode);
        let git = ZoneCGit { zone };
        let cargo = Arc::new(ShellCargo::new(
            Box::new(cargo),
            worktree.path.clone(),
            Arc::clone(turn_mode),
        ));
        let git = Arc::new(ShellGit::new(
            Box::new(git),
            worktree.path.clone(),
            Arc::clone(turn_mode),
        ));
        let map = WorktreeMap::new(
            self.clone(),
            worktree.path.clone(),
            Arc::clone(&git),
            Arc::clone(&reads),
        );
        let verify_tools = VerifyTools {
            git: Arc::clone(&git),
            cargo: Arc::clone(&cargo),
            hasher,
            reader,
            indexer,
        };
        let verifier = Verifier::new(verify_tools, worktree.path.clone(), Arc::clone(turn_mode));
        let teams = self.team_proposals((repo_root, backend, &worktree.id), turn_mode, asks);
        let tools = AgentCapsuleTools::new(McpHandler::new(self.collective.clone()))
            .with_teams(teams)
            .with_shell_cargo(cargo)
            .with_shell_git(git)
            .with_shell(shell)
            .with_verify(Arc::new(verifier))
            .with_surgical_map(Arc::new(SurgicalMap::new(Box::new(map))))
            .with_surgical_reads(reads)
            .with_surgical_edits(Arc::new(edits))
            .with_file_search(search)
            .with_file_creates(creates);
        (tools, AcceptedCode::new(Box::new(delivery)))
    }

    pub(crate) fn handle_agent_prompt(
        &self,
        params: Value,
        peer: Option<&mut dyn PeerAsk>,
    ) -> RpcResult {
        let req: AgentPromptParams = parse_params(params)?;
        let slot = self.agent_slot(&req.repo_path, &req.id)?;
        if req.keep {
            self.prompt_kept(&slot, req, peer)
        } else {
            self.prompt(&slot, req, peer)
        }
    }

    /// Runs the turn, and says what `agent/prompt` answers.
    pub(crate) fn prompt(
        &self,
        slot: &AgentSlot,
        req: AgentPromptParams,
        peer: Option<&mut dyn PeerAsk>,
    ) -> RpcResult {
        let turn = self.run_turn(slot, req, peer);
        self.close_if_idle(slot);
        let out = turn?;
        let turn_usage: TurnSpendSummary = out.usage.summary();
        Ok(json!({
            "report": out.report,
            "text": turn_text(&out.report),
            "images": out.images,
            "proxyKilled": slot.proxy_killed(),
            "quotaProblem": out.quota_problem,
            "quotaWarnings": self.take_soft_warnings(slot),
            "turnUsage": turn_usage,
            "budgetRemaining": self.budget_remaining(),
        }))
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
        // Before anything of the turn changes, so a refused image only
        // refuses this message.
        let images = copies_of(slot, &req.images)?;
        let news = slot.accepted.before_turn();
        self.make_ready(slot, &mut **backend)?;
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
        let turn = slot.next_turn();
        slot.stats.set_turn(turn);
        let relay = TurnRelay::new(ctx, turn, peer, req.confirm);
        let relay = Mutex::new(relay);
        let metered = Metered::new(&relay, |tokens, cost| {
            // A tripped global cap is reported once the turn ends.
            let _ = self.record_usage(tokens, cost);
        });
        let mut recorded = Recorded::new(metered, &slot.info.id, turn);
        let prompt = PromptRequest {
            session_id: slot.info.session_id.clone(),
            prompt: match news {
                Some(news) => format!("{news}\n{}", req.prompt),
                None => req.prompt,
            },
            mode,
            images,
        };
        let before = self.images_of(slot);
        // The agent's tools ask from their own threads while the turn runs.
        let result = thread::scope(|scope| {
            let (_open, incoming) = slot.asks.open();
            let relay = &relay;
            let decide = |ask: &_| (&*relay).permission(ask);
            let choose = |question: &_| {
                relay
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .choose(question)
            };
            scope.spawn(move || incoming.answer_with(decide, choose));
            backend.send_prompt_hooked(&prompt, &mut recorded)
        });
        // Recorded whatever happened, so a failed turn still counts.
        slot.stats.record(recorded.records());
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
        Ok(TurnOutcome {
            images: agent_images::made(&before, self.images_of(slot)),
            report,
            usage,
            quota_problem,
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
            "goals": self.goals.list(),
            "areas": self.goals.list_areas(),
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

/// The assistant's text for one turn, joined from its text deltas.
pub(crate) fn turn_text(report: &TurnReport) -> String {
    report
        .events
        .iter()
        .filter_map(|ev| match ev {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// The confined parser helper for the syntax step: `bwrap` from `path_var`
/// and the helper installed next to the daemon (`trampoline`).
fn indexer_sandbox(trampoline: &Path, path_var: Option<&OsStr>) -> Option<IndexerSandbox> {
    Some(IndexerSandbox {
        bubblewrap: Bubblewrap::find(path_var)?,
        trampoline: trampoline.to_path_buf(),
        helper: find_indexer(trampoline)?,
    })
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
