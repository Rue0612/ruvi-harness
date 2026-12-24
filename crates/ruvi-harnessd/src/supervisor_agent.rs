//! `agent/*` JSON-RPC handlers on [`Supervisor`]: start an agent from a
//! `[plugin.ruvi-harness.config.agents.<id>]` table in Zone A, send it prompts, cancel a
//! turn and stop it (harness ADRs `0003` and `0006`).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use collective::mcp::McpHandler;
use ruvi_harness_sandbox::{Bubblewrap, DEFAULT_CONSOLE_TIMEOUT, ExecutionMode, ZoneLauncher};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_chat_read::{MarkedMessage, MarkedMessages};
use crate::agent_confirm::ConfirmContext;
use crate::agent_diagnostics::EditorDiagnostics;
use crate::agent_mcp_service::AgentCapsuleTools;
use crate::agent_output::TurnRelay;
use crate::agent_shell::{Shell, ZoneCShell};
use crate::agent_shell_cargo::{ShellCargo, TurnMode};
use crate::agent_shell_cargo_zone::ZoneCCargo;
use crate::agent_shell_git::{ShellGit, ZoneCGit};
use crate::agent_stats::{AgentStats, Recorded};
use crate::agent_surgical::{SurgicalReads, SymbolSource, ZoneCReader};
use crate::agent_surgical_edit::{SurgicalEdits, ZoneCWriter};
use crate::agent_surgical_map::SurgicalMap;
use crate::agent_turn_asks::TurnAsks;
use crate::agent_verify::{HASH_PROGRAM, READ_PROGRAM, Verifier, VerifyTools, ZoneCProgram};
use crate::agent_zone_c::{CommandConsole, CommandLeases, ZoneCCommand};
use crate::agents::{AGENTS_DIR, AgentSlot, LaunchInputs, launch};
use crate::backend::{AgentEvent, PromptRequest, TurnHooks, TurnReport};
use crate::cartography::{IndexerSandbox, find_indexer};
use crate::last_agent;
use crate::peer::PeerAsk;
use crate::spend::Metered;
use crate::supervisor::{
    AGENT_ERROR, CANCELLED, INVALID_PARAMS, QUOTA_EXHAUSTED, RpcError, RpcResult, Supervisor,
    WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_surgical_map::WorktreeMap;
use crate::worktrees::{AgentGit, AgentWorktree, WorktreeStore, project_key};

/// Directory under an agent's own directory holding its console commands'
/// private temporary directories.
const CONSOLE_DIR: &str = "console";
/// The agent's own git directory, inside its directory.
const GIT_DIR: &str = "git";
/// Directory under an agent's own directory used as its `CARGO_TARGET_DIR`.
const CARGO_TARGET_SUBDIR: &str = "target";
/// The daemon's search path, passed to Zone C.
const PATH_ENV: &str = "PATH";
/// The daemon's home, whose `.cargo` and `.rustup` Zone C may read.
const HOME_ENV: &str = "HOME";

/// Stop reason of a turn ended by `agent/cancel`, in both protocols.
const STOP_CANCELLED: &str = "cancelled";

/// Longest `agent/list` waits for a change. A client that left meanwhile
/// holds its connection until then.
const LIST_WAIT: Duration = Duration::from_secs(30);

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
pub(crate) struct AgentPromptParams {
    pub(crate) repo_path: PathBuf,
    pub(crate) id: String,
    pub(crate) prompt: String,
    #[serde(default, with = "optional_mode")]
    pub(crate) mode: Option<ExecutionMode>,
    /// Ask the client with `agent/confirm` when a tool needs permission
    /// (harness ADR `0004`); without it every such tool is denied.
    #[serde(default)]
    pub(crate) confirm: bool,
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
    /// files with read-only programs in the same Zone C.
    fn console_tools(
        &self,
        worktree: &AgentWorktree,
        git: &AgentGit,
        agent_dir: &Path,
        trampoline: &Path,
        turn_mode: &Arc<TurnMode>,
        asks: &Arc<TurnAsks>,
    ) -> AgentCapsuleTools {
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
        });
        let cargo = ZoneCCargo {
            zone: Arc::clone(&zone),
            target_dir: agent_dir.join(CARGO_TARGET_SUBDIR),
            home: std::env::var_os(HOME_ENV).map(PathBuf::from),
            timeout: DEFAULT_CONSOLE_TIMEOUT,
        };
        let shell = Shell::new(
            Box::new(ZoneCShell(cargo.clone())),
            worktree.path.clone(),
            Arc::clone(turn_mode),
            Arc::clone(asks),
        );
        let program = |program| -> Box<dyn CommandConsole> {
            Box::new(ZoneCProgram {
                zone: Arc::clone(&zone),
                program,
            })
        };
        let (hasher, reader) = (program(HASH_PROGRAM), program(READ_PROGRAM));
        let reads = SurgicalReads::new(
            Box::new(ZoneCReader {
                zone: Arc::clone(&zone),
            }),
            worktree.path.clone(),
            indexer
                .clone()
                .map(|sandbox| -> Box<dyn SymbolSource> { Box::new(sandbox) }),
        );
        let reads = Arc::new(reads);
        let edits = SurgicalEdits::new(
            Arc::clone(&reads),
            Box::new(ZoneCWriter {
                zone: Arc::clone(&zone),
            }),
            Arc::clone(turn_mode),
        );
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
        AgentCapsuleTools::new(McpHandler::new(self.collective.clone()))
            .with_shell_cargo(cargo)
            .with_shell_git(git)
            .with_shell(shell)
            .with_verify(Arc::new(verifier))
            .with_surgical_map(Arc::new(SurgicalMap::new(Box::new(map))))
            .with_surgical_reads(reads)
            .with_surgical_edits(Arc::new(edits))
    }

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
        let git = AgentGit::new(agent_dir.join(GIT_DIR));
        let turn_mode = Arc::new(TurnMode::default());
        let asks = Arc::new(TurnAsks::default());
        let diagnostics = Arc::new(EditorDiagnostics::new(worktree.path.clone()));
        let marked = Arc::new(MarkedMessages::default());
        let stats = Arc::new(AgentStats::open(self.collective.data_dir(), &worktree.id));
        let tools = self
            .console_tools(&worktree, &git, &agent_dir, &trampoline, &turn_mode, &asks)
            .with_stats(Arc::clone(&stats))
            .with_diagnostics(Arc::clone(&diagnostics))
            .with_marked(Arc::clone(&marked));
        let launched = launch(&LaunchInputs {
            backend_id: &req.backend,
            config: &config,
            worktree: &worktree,
            store: &store,
            git,
            agent_dir: agent_dir.clone(),
            trampoline: &trampoline,
            lease_id,
            mcp_service: Arc::new(tools),
            turn_mode: Arc::clone(&turn_mode),
            asks,
            editor_diagnostics: diagnostics,
            marked,
            stats,
            changes: Arc::clone(self.agents.changes()),
        });
        match launched {
            Ok((slot, capabilities)) => {
                let slot = self.agents.insert(slot);
                // The home only offers another agent first without it.
                let _ = last_agent::save(self.collective.data_dir(), &req.backend);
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
    pub(crate) fn run_turn(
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
            activity: &slot.activity,
        };
        let mut backend = slot
            .backend
            .lock()
            .map_err(|_| (AGENT_ERROR, format!("agent `{}` crashed", req.id)))?;
        if slot.proxy_killed() {
            return Err((
                AGENT_ERROR,
                format!("agent `{}` was stopped by the egress kill-switch", req.id),
            ));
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
        self.sync_git(slot)?;
        // Under the lock, so a queued prompt cannot replace them mid-turn.
        slot.editor_diagnostics.replace(req.diagnostics.as_ref());
        slot.marked.replace(req.marked);
        // Under the lock too, so a prompt queued behind this turn cannot
        // change what this turn's tools may do. Declared after `backend`, so
        // it drops first: Plan again before the next turn takes the lock.
        let _mode = slot.turn_mode.for_turn(mode);
        // Numbered under the lock, so numbers follow the order turns run.
        let _working = slot.activity.turn(&req.prompt);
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
            prompt: req.prompt,
            mode,
        };
        // The agent's tools ask from their own threads while the turn runs.
        let result = thread::scope(|scope| {
            let (_open, incoming) = slot.asks.open();
            scope.spawn(|| incoming.answer_with(|ask| (&relay).permission(ask)));
            backend.send_prompt_hooked(&prompt, &mut recorded)
        });
        // Recorded whatever happened, so a failed turn still counts.
        slot.stats.record(recorded.records());
        let ended_normally = result.as_ref().is_ok_and(ended_normally);
        let agent_problem = slot
            .spend()
            .record(&recorded.hooks().usage(), ended_normally);
        let report = result.map_err(err_code(AGENT_ERROR))?;
        let global_problem = self.check_session_budgets().err().map(|(_, msg)| msg);
        let problems: Vec<String> = agent_problem.into_iter().chain(global_problem).collect();
        let problem = (!problems.is_empty()).then(|| problems.join("; "));
        Ok((report, problem))
    }

    /// Shows the agent the checkpoints made since its last turn.
    fn sync_git(&self, slot: &AgentSlot) -> Result<(), RpcError> {
        let info = &slot.info;
        WorktreeStore::open(&info.repo_root, self.collective.data_dir())
            .and_then(|store| store.sync_agent_git(&info.worktree, &info.branch, &slot.git))
            .map_err(err_code(WORKTREE_ERROR))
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

    /// The configured agents, for completion and the home: id and kind only,
    /// never the command, environment or credentials of an agent. `last` is
    /// the one started last, when there is one.
    pub(crate) fn handle_backend_list(&self) -> Value {
        let backends: Vec<Value> = self
            .config
            .agents
            .iter()
            .map(|(id, backend)| json!({ "id": id, "kind": backend.kind }))
            .collect();
        let last = last_agent::load(self.collective.data_dir())
            .filter(|id| self.config.agents.contains_key(id));
        json!({ "backends": backends, "last": last })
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
        json!({ "agents": self.agents.list(), "seen": seen })
    }

    pub(crate) fn agent_slot(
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

fn unknown_agent(id: &str) -> RpcError {
    (INVALID_PARAMS, format!("no running agent `{id}`"))
}
