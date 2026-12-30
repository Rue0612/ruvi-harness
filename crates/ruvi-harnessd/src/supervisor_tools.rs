//! The tools an agent gets: the harness's own and those the user added, all on
//! the agent's Zone C.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use collective::mcp::McpHandler;
use ruvi_harness_sandbox::{DEFAULT_CONSOLE_TIMEOUT, RunStop, Sandboxes};

use crate::agent_accepted::{AcceptedCode, WithAcceptedCode};
use crate::agent_file_create::FileCreates;
use crate::agent_file_search::FileSearch;
use crate::agent_find_uses::FindUses;
use crate::agent_help::WithHelp;
use crate::agent_mcp_service::{AgentCapsuleTools, AgentToolService};
use crate::agent_shell_cargo::{ShellCargo, TurnMode};
use crate::agent_shell_cargo_zone::ZoneCCargo;
use crate::agent_shell_git::{ShellGit, ZoneCGit};
use crate::agent_stats::AgentStats;
use crate::agent_surgical::{SurgicalReads, ZoneCReader};
use crate::agent_surgical_edit::{SurgicalEdits, ZoneCWriter};
use crate::agent_surgical_map::SurgicalMap;
use crate::agent_team_forms::WithTeamForms;
use crate::agent_turn_asks::TurnAsks;
use crate::agent_verify::{HASH_PROGRAM, Verifier, VerifyTools, ZoneCProgram};
use crate::agent_zone_c::{CommandConsole, CommandLeases, ZoneCCommand};
use crate::allowed::request_tool::WithRequests;
use crate::allowed::requests::Who;
use crate::cartography::{IndexerSandbox, find_indexer};
use crate::config_tools::{InstalledTool, resolve_all};
use crate::git::Git;
use crate::supervisor::{AGENT_ERROR, RpcError, Supervisor, err_code};
use crate::supervisor_accepted::Delivery;
use crate::supervisor_surgical_map::WorktreeMap;
use crate::supervisor_team_talk::AgentTalk;
use crate::tool_plugins::{ToolPlugins, ZoneCTools};
use crate::worktrees::{AgentGit, AgentWorktree};

/// Directory under an agent's own directory holding its console commands'
/// private temporary directories.
const CONSOLE_DIR: &str = "console";
/// Directory under an agent's own directory used as its `CARGO_TARGET_DIR`.
const CARGO_TARGET_SUBDIR: &str = "target";
/// The daemon's search path, passed to Zone C.
const PATH_ENV: &str = "PATH";
/// The daemon's home, whose `.cargo` and `.rustup` Zone C may read.
const HOME_ENV: &str = "HOME";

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
    pub(crate) own_program: &'a Path,
    /// Ends the commands when the agent is stopped.
    pub(crate) commands: RunStop,
    /// The tools that the user added.
    pub(crate) plugins: Vec<InstalledTool>,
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
    /// The tools that the user added. One that can't be used stops the agent, so
    /// nobody finds out later that it worked without it. They can change files,
    /// so an agent that `only_reads` has none.
    pub(crate) fn installed_tools(&self, only_reads: bool) -> Result<Vec<InstalledTool>, RpcError> {
        if only_reads {
            return Ok(Vec::new());
        }
        resolve_all(&self.config.tools, &self.sidecars_dir).map_err(err_code(AGENT_ERROR))
    }

    /// An agent's own `tools`, with what it shares with others: its requests
    /// for access, accepted code, the talk of its team and Ruvi's help.
    pub(crate) fn shared_tools(
        &self,
        tools: Arc<dyn AgentToolService>,
        accepted: &Arc<AcceptedCode>,
        talk: AgentTalk,
        mode: &Arc<TurnMode>,
        stats: &Arc<AgentStats>,
    ) -> Arc<dyn AgentToolService> {
        let asks = Box::new(talk.clone());
        let tools = WithRequests::new(tools, asks, Arc::clone(mode), Arc::clone(stats));
        let tools = Arc::new(WithAcceptedCode::new(Arc::new(tools), Arc::clone(accepted)));
        let tools = Arc::new(WithTeamForms::new(tools, Box::new(talk), Arc::clone(stats)));
        Arc::new(WithHelp::new(tools, self.help.clone(), Arc::clone(stats)))
    }

    /// The console tools (`shell_cargo`, `shell_git`, `verify`, and the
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
            own_program,
            commands,
            plugins,
        } = place;
        let path_var = std::env::var_os(PATH_ENV);
        let indexer = indexer_sandbox(own_program);
        let zone = Arc::new(ZoneCCommand {
            sandboxes: Sandboxes::new(own_program.to_path_buf()),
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
        let who = Who::new(repo_root, &worktree.id);
        let allowed = self.allowed_tool(who, &zone, cargo.home.clone(), turn_mode);
        let runner = Box::new(ZoneCTools(cargo.clone()));
        let plugins = ToolPlugins::new(plugins, runner, Arc::clone(turn_mode));
        let hasher: Arc<dyn CommandConsole> = Arc::new(ZoneCProgram {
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
        let git = Arc::new(ShellGit::new(
            Box::new(git),
            worktree.path.clone(),
            Arc::clone(turn_mode),
        ));
        let tests = self.test_record((repo_root, &worktree.id), &git, &hasher);
        let cargo = ShellCargo::new(
            Box::new(cargo),
            worktree.path.clone(),
            Arc::clone(turn_mode),
        );
        let cargo = Arc::new(cargo.with_test_record(tests));
        let path = worktree.path.clone();
        let map = WorktreeMap::new(self.clone(), path, Arc::clone(&git), Arc::clone(&reads));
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
            .with_allowed(allowed)
            .with_verify(Arc::new(verifier))
            .with_find_uses(FindUses::new(Box::new(map.clone())))
            .with_surgical_map(Arc::new(SurgicalMap::new(Box::new(map))))
            .with_surgical_reads(reads)
            .with_surgical_edits(Arc::new(edits))
            .with_file_search(search)
            .with_file_creates(creates)
            .with_plugins(plugins);
        (tools, AcceptedCode::new(Box::new(delivery)))
    }
}

/// The confined parser helper for the syntax step, with the helper installed
/// next to the daemon (`own_program`).
fn indexer_sandbox(own_program: &Path) -> Option<IndexerSandbox> {
    let sandboxes = Sandboxes::new(own_program.to_path_buf());
    if !sandboxes.available() {
        return None;
    }
    let helper = find_indexer(own_program)?;
    Some(IndexerSandbox { sandboxes, helper })
}
