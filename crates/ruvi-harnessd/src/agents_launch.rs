//! Zone A agent launch: prepares the agent's directories, starts its egress
//! proxy and MCP socket, spawns the backend inside `bwrap` + Landlock, and
//! opens the provider session.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use ruvi_harness_sandbox::{
    CanaryRegistry, DEFAULT_CONSOLE_FSIZE_BYTES, DEFAULT_CONSOLE_NOFILE, DEFAULT_PROXY_SOCKET_NAME,
    EgressHost, EgressPolicy, EgressProxyServer, MCP_SOCKET_NAME, ResourceLimits, RunStop,
    ZoneASpec, ZoneLauncher, watch_envrc, write_canary_env_file,
};

use crate::agent_accepted::AcceptedCode;
use crate::agent_activity::{Activity, Changes};
use crate::agent_chat_read::MarkedMessages;
use crate::agent_diagnostics::EditorDiagnostics;
use crate::agent_home::{self, AgentHome};
use crate::agent_images;
use crate::agent_mcp::AgentMcpServer;
use crate::agent_mcp_service::AgentToolService;
use crate::agent_shell_cargo::TurnMode;
use crate::agent_stats::AgentStats;
use crate::agent_stop::{cut_off, kill_switch};
use crate::agent_turn_asks::TurnAsks;
use crate::agents::{AGENT_LOG, AgentInfo, AgentSlot, Claim, ZoneResources};
use crate::backend::acp::AcpBackend;
use crate::backend::driver::DriverBackend;
use crate::backend::mcp_server::McpServerSpec;
use crate::backend::{
    AgentBackend, BackendCapabilities, BackendKind, CancelHandle, SessionOpenRequest,
};
use crate::chats::{Chat, remove_tree};
use crate::config_backends::{BackendConfig, expand_home};
use crate::limits::Saved;
use crate::shim;
use crate::sign_in::{Renewal, SignIn, SignInError};
use crate::spend::AgentSpend;
use crate::supervisor_models::RunningModel;
use crate::worktrees::{AgentGit, AgentWorktree, WorktreeError, WorktreeStore};

/// Per-agent directory holding only its `proxy.sock`.
const PROXY_DIR: &str = "proxy";
/// Per-agent directory holding only its MCP socket.
const MCP_DIR: &str = "mcp";
/// Per-agent private `TMPDIR`.
const TMP_DIR: &str = "tmp";
/// The agent's private home, inside its `TMPDIR`.
const HOME_DIR: &str = "home";
/// Filename of the per-agent canary `.env` overlay inside `agent_dir`.
pub(crate) const CANARY_ENV_FILE: &str = "canary.env";
/// Worktree `.env` file checked for honeypot substitution before launch.
const WORKTREE_DOT_ENV: &str = ".env";
/// Environment variable naming the agent's home.
pub(crate) const HOME_ENV: &str = "HOME";
/// Environment variable naming the executable search path.
pub(crate) const PATH_ENV: &str = "PATH";

/// Everything [`launch`] needs that the supervisor already resolved.
pub struct LaunchInputs<'a> {
    /// Backend id.
    pub backend_id: &'a str,
    /// Backend table from trusted config (already validated).
    pub config: &'a BackendConfig,
    /// The fresh worktree the agent works in.
    pub worktree: &'a AgentWorktree,
    /// The repository's worktrees.
    pub store: &'a WorktreeStore,
    /// The agent's own git directory, inside `agent_dir`, filled by
    /// [`launch`] and mounted read-only.
    pub git: AgentGit,
    /// This agent's directory (created empty by [`launch`]).
    pub agent_dir: PathBuf,
    /// The `sandbox-exec` trampoline (`ruvi-harnessd` itself).
    pub trampoline: &'a Path,
    /// The spending limits the user chose.
    pub limits: Saved,
    /// Quota lease taken for this agent.
    pub lease_id: u64,
    /// MCP tools served to this agent on its own socket.
    pub mcp_service: Arc<dyn AgentToolService>,
    /// The current turn's execution mode, shared with those tools.
    pub turn_mode: Arc<TurnMode>,
    /// Where those tools ask the user of the current turn.
    pub asks: Arc<TurnAsks>,
    /// Ends the commands those tools run.
    pub commands: RunStop,
    /// The current turn's editor diagnostics, shared with those tools.
    pub editor_diagnostics: Arc<EditorDiagnostics>,
    /// The messages the current turn replies to, shared with those tools.
    pub marked: Arc<MarkedMessages>,
    /// The accepted code those tools deliver.
    pub accepted: Arc<AcceptedCode>,
    /// The task's flight recorder.
    pub stats: Arc<AgentStats>,
    /// Counts what changes in the agents.
    pub changes: Arc<Changes>,
    /// The right to the agent's chat and worktree, which it keeps while it runs.
    pub claim: Arc<Claim>,
    /// Where the agent's memory is kept.
    pub memory: PathBuf,
    /// The model it runs, or `None` for the one it uses by itself.
    pub model: Option<String>,
    /// The chat to go on with, for an agent that ran before.
    pub resume: Option<&'a Chat>,
    /// What it hears before its first turn.
    pub told_first: Option<String>,
    /// The login it uses, if the harness keeps one for it.
    pub sign_in: Option<&'a SignIn>,
    /// Most sensitive values the worktree's `.env` may have.
    pub max_env_secrets: usize,
}

/// Why an agent could not start.
#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    /// An injected header's value file is missing, unreadable or empty.
    #[error("cannot read the header value for `{host}` from `{path}`: {reason}")]
    InjectValue {
        /// Credential host.
        host: String,
        /// Value file.
        path: PathBuf,
        /// What went wrong.
        reason: String,
    },
    /// A home file could not be placed.
    #[error("cannot place home file `{0}`: {1}")]
    HomeFile(PathBuf, io::Error),
    /// The sandbox could not be built.
    #[error(transparent)]
    Sandbox(#[from] ruvi_harness_sandbox::SandboxError),
    /// The backend failed to start or answer.
    #[error(transparent)]
    Backend(#[from] crate::backend::BackendError),
    /// The agent's MCP socket could not be created.
    #[error("cannot create the agent's MCP socket: {0}")]
    McpSocket(#[from] crate::socket::SocketError),
    /// The agent's git directory could not be written.
    #[error(transparent)]
    Git(#[from] WorktreeError),
    /// The agents' own login can't be used.
    #[error(transparent)]
    SignIn(#[from] SignInError),
    /// Nobody is signed in with the agents' own login.
    #[error("agent `{0}` is not signed in: choose Sign-ins in :Harness")]
    NotSignedIn(String),
    /// Filesystem or proxy failure.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Per-agent directories created with `0700` permissions before launch.
struct AgentDirs {
    proxy_dir: PathBuf,
    mcp_dir: PathBuf,
    tmp_dir: PathBuf,
    home: PathBuf,
}

/// The backend object that speaks `config.kind`'s protocol over `command`,
/// logging its stderr to `log`.
pub(crate) fn start_backend(
    backend_id: &str,
    config: &BackendConfig,
    command: Command,
    log: &Path,
) -> Box<dyn AgentBackend + Send> {
    let turn = Duration::from_secs(config.turn_timeout_secs);
    match config.kind {
        BackendKind::Driver => Box::new(
            DriverBackend::from_command(backend_id, command)
                .with_turn_timeout(turn)
                .with_stderr_log(log.to_path_buf()),
        ),
        BackendKind::Acp => Box::new(
            AcpBackend::from_command(backend_id, command)
                .with_turn_timeout(turn)
                .with_stderr_log(log.to_path_buf()),
        ),
    }
}

/// The program of an agent of the config, and its arguments.
pub(crate) fn program_of(config: &BackendConfig) -> (PathBuf, Vec<OsString>) {
    let args = config.command[1..].iter().map(OsString::from);
    (expand_home(&config.command[0]), args.collect())
}

/// Starts the proxy, the MCP socket and the backend in Zone A, then opens a
/// session in the worktree. Fails closed: without its proxy or its MCP socket
/// the agent does not start.
pub fn launch(input: &LaunchInputs<'_>) -> Result<(AgentSlot, BackendCapabilities), LaunchError> {
    let LaunchInputs {
        backend_id,
        config,
        worktree,
        ..
    } = *input;
    let agent_dir = input.agent_dir.clone();
    let _ = remove_tree(&agent_dir);
    let dirs = prepare_agent_dirs(input, &agent_dir)?;
    let (home, renewal) = prepare_home(input, &dirs)?;

    let kill_target: Arc<Mutex<Option<CancelHandle>>> = Arc::new(Mutex::new(None));
    let (proxy, mcp, secrets, canary_env) =
        start_servers(input, &agent_dir, &dirs, Arc::clone(&kill_target))?;

    let path_var = config.search_path();
    let tools: Vec<PathBuf> = tool_paths(config);
    let tool_refs: Vec<&Path> = tools.iter().map(PathBuf::as_path).collect();
    let ro_refs = path_pairs(&home.read_only);
    let writable_refs = path_pairs(&home.writable);
    let helper_dir = shim::git_helper_dir(path_var.as_deref())?;
    let home_str = dirs.home.to_string_lossy().into_owned();
    let mut env: Vec<(&str, &str)> = vec![(HOME_ENV, home_str.as_str())];
    env.extend(config.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let spec = ZoneASpec {
        worktree: &worktree.path,
        git: input.git.zone(),
        tmp_dir: &dirs.tmp_dir,
        proxy_socket_dir: &dirs.proxy_dir,
        mcp_socket_dir: Some(&dirs.mcp_dir),
        callback_dir: None,
        path_var: path_var.as_deref(),
        home: None,
        limits: agent_limits(),
        extra_env: &env,
        tool_paths: &tool_refs,
        read_only_files: &ro_refs,
        writable_dirs: &writable_refs,
        shimmed_programs: shim::SHIMMED_PROGRAMS,
        hidden_dirs: &helper_dir.as_deref().into_iter().collect::<Vec<_>>(),
        canary_env_file: canary_env.as_deref(),
    };
    let launcher = ZoneLauncher::new(input.trampoline.to_path_buf(), path_var.as_deref());
    let (program, args) = program_of(config);
    let (command, guard) = launcher.zone_a_command(&spec, program.as_os_str(), &args)?;

    let log = agent_dir.join(AGENT_LOG);
    let mut backend = start_backend(backend_id, config, command, &log);
    let caps = backend.initialize()?;
    let session = backend.open_session(&SessionOpenRequest {
        task_id: worktree.id.clone(),
        cwd: worktree.path.clone(),
        model: input.model.clone(),
        resume_session_id: input
            .resume
            .filter(|chat| chat.has_session())
            .map(|chat| chat.session_id.clone()),
        capsule_context: input.told_first.clone(),
        mcp_servers: harness_mcp_servers(input.trampoline),
    })?;
    let cancel = backend.cancel_handle(&session.session_id)?;
    *kill_target.lock().unwrap_or_else(PoisonError::into_inner) = Some(cancel.clone());
    if proxy.is_killed() {
        cut_off(&cancel, &input.commands);
    }
    let slot = AgentSlot {
        info: agent_info(input, session.session_id, log),
        images_dir: agent_images::dir_in(&dirs.home, &caps),
        git: input.git.clone(),
        backend: Arc::new(Mutex::new(backend)),
        cancel,
        lease_id: input.lease_id,
        permission_timeout: Duration::from_secs(config.permission_timeout_secs),
        turn_mode: Arc::clone(&input.turn_mode),
        asks: Arc::clone(&input.asks),
        commands: input.commands.clone(),
        editor_diagnostics: Arc::clone(&input.editor_diagnostics),
        marked: Arc::clone(&input.marked),
        accepted: Arc::clone(&input.accepted),
        stats: Arc::clone(&input.stats),
        activity: Activity::new(
            Arc::clone(&input.changes),
            input.resume.and_then(|chat| chat.title.clone()),
        ),
        chat: input.claim.chat.key().clone(),
        model: Mutex::new(RunningModel::new(input.model.clone())),
        secrets,
        stopped: AtomicBool::new(false),
        turns: AtomicU64::new(0),
        spend: Mutex::new(AgentSpend::new(
            &worktree.id,
            input.limits.cap(config.spend_cap()),
        )),
        resources: Mutex::new(Some(ZoneResources {
            proxy,
            mcp,
            _guard: guard,
            agent_dir,
            _renewal: renewal,
            _claim: Arc::clone(&input.claim),
        })),
    };
    Ok((slot, caps))
}

pub(crate) fn path_pairs(pairs: &[(PathBuf, PathBuf)]) -> Vec<(&Path, &Path)> {
    let paths = pairs.iter();
    paths.map(|(s, d)| (s.as_path(), d.as_path())).collect()
}

fn agent_info(input: &LaunchInputs<'_>, session_id: String, log: PathBuf) -> AgentInfo {
    let worktree = input.worktree;
    AgentInfo {
        id: worktree.id.clone(),
        backend: input.backend_id.to_owned(),
        repo_root: input.store.repo_root().to_path_buf(),
        worktree: worktree.path.clone(),
        branch: worktree.branch.clone(),
        session_id,
        log,
    }
}

/// Creates the agent's directories and fills its git directory.
fn prepare_agent_dirs(
    input: &LaunchInputs<'_>,
    agent_dir: &Path,
) -> Result<AgentDirs, LaunchError> {
    let proxy_dir = agent_dir.join(PROXY_DIR);
    let mcp_dir = agent_dir.join(MCP_DIR);
    let tmp_dir = agent_dir.join(TMP_DIR);
    let home = tmp_dir.join(HOME_DIR);
    for dir in [agent_dir, &tmp_dir, &home, &proxy_dir, &mcp_dir] {
        ensure_private_dir(dir)?;
    }
    let AgentWorktree { path, branch, .. } = input.worktree;
    input.store.sync_agent_git(path, branch, &input.git)?;
    Ok(AgentDirs {
        proxy_dir,
        mcp_dir,
        tmp_dir,
        home,
    })
}

/// Fills the agent's home, with the login the harness keeps for it.
fn prepare_home(
    input: &LaunchInputs<'_>,
    dirs: &AgentDirs,
) -> Result<(AgentHome, Option<Renewal>), LaunchError> {
    let mut home = agent_home::prepare(input.config, &dirs.home, &input.memory)?;
    let renewal = input
        .sign_in
        .map(|sign_in| sign_in.lend(&dirs.home, &mut home))
        .transpose()?;
    Ok((home, renewal))
}

/// Starts the agent's egress proxy in `proxy_dir` and its MCP socket in
/// `mcp_dir`, each a private directory with one socket, and generates the
/// canary `.env` overlay when the worktree contains `.env`. The secrets of its
/// `.envrc` are watched too.
fn start_servers(
    input: &LaunchInputs<'_>,
    agent_dir: &Path,
    dirs: &AgentDirs,
    kill_target: Arc<Mutex<Option<CancelHandle>>>,
) -> Result<
    (
        EgressProxyServer,
        AgentMcpServer,
        Arc<CanaryRegistry>,
        Option<PathBuf>,
    ),
    LaunchError,
> {
    let (policy, mut registry) = egress_policy(input.backend_id, input.config)?;
    let canary_env = prepare_canary_env(
        &input.worktree.path,
        agent_dir,
        &mut registry,
        input.max_env_secrets,
    )?;
    watch_envrc(&input.worktree.path, &mut registry, input.max_env_secrets)?;
    let registry = Arc::new(registry);
    let on_kill = kill_switch(
        input.worktree.id.clone(),
        kill_target,
        input.commands.clone(),
    );
    let proxy = EgressProxyServer::start(
        dirs.proxy_dir.join(DEFAULT_PROXY_SOCKET_NAME),
        policy,
        Arc::clone(&registry),
        Some(on_kill),
    )?;
    let mcp = AgentMcpServer::start(
        dirs.mcp_dir.join(MCP_SOCKET_NAME),
        &input.worktree.id,
        Arc::clone(&input.mcp_service),
    )?;
    Ok((proxy, mcp, registry, canary_env))
}

/// If `<worktree>/.env` exists, writes a read-only (`0400`) canary `.env`
/// overlay into `<agent_dir>/canary.env` and registers its real secrets and
/// canaries in `registry`. Fails closed if `.env` is a symlink.
fn prepare_canary_env(
    worktree: &Path,
    agent_dir: &Path,
    registry: &mut CanaryRegistry,
    max_secrets: usize,
) -> Result<Option<PathBuf>, LaunchError> {
    let source_env = worktree.join(WORKTREE_DOT_ENV);
    match fs::symlink_metadata(&source_env) {
        Ok(meta) => {
            if !meta.file_type().is_file() {
                return Err(LaunchError::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing symlink or non-regular worktree .env file",
                )));
            }
            let dest = agent_dir.join(CANARY_ENV_FILE);
            write_canary_env_file(&source_env, &dest, registry, max_secrets)?;
            Ok(Some(dest))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(LaunchError::Io(err)),
    }
}

/// The daemon-generated MCP server list for an agent: the in-zone bridge to
/// its own socket. Fails closed: without a usable bridge the agent starts
/// with no MCP server at all, never with another one, and the log says why.
pub(crate) fn harness_mcp_servers(trampoline: &Path) -> Vec<McpServerSpec> {
    McpServerSpec::harness_bridge(trampoline).map_or_else(
        || {
            eprintln!(
                "ruvi-harnessd: agent starts without MCP: trampoline {} is not an absolute path",
                trampoline.display()
            );
            Vec::new()
        },
        |server| vec![server],
    )
}

/// Agents run for a long time, so there is no CPU-time cap.
pub(crate) const fn agent_limits() -> ResourceLimits {
    ResourceLimits {
        cpu_secs: None,
        fsize_bytes: Some(DEFAULT_CONSOLE_FSIZE_BYTES),
        nofile: Some(DEFAULT_CONSOLE_NOFILE),
        address_space_bytes: None,
    }
}

/// Configured tool paths plus the directory of the program itself.
pub(crate) fn tool_paths(config: &BackendConfig) -> Vec<PathBuf> {
    let mut tools: Vec<PathBuf> = config.tool_paths.iter().map(|p| expand_home(p)).collect();
    let program = expand_home(&config.command[0]);
    if let Some(dir) = program.parent().filter(|_| program.is_absolute()) {
        tools.push(dir.to_path_buf());
    }
    tools.extend(config.program_dir.clone());
    tools
}

/// The allowlist and injected headers; each header value is registered as a
/// secret, so the proxy's scanner trips if a request it can read carries it.
fn egress_policy(
    backend_id: &str,
    config: &BackendConfig,
) -> Result<(EgressPolicy, CanaryRegistry), LaunchError> {
    let hosts = config
        .agent_hosts(backend_id)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err.to_string()))?;
    let mut policy = EgressPolicy::new(hosts);
    let mut registry = CanaryRegistry::new();
    for inject in &config.inject {
        let path = expand_home(&inject.value_file);
        let fail = |reason: String| LaunchError::InjectValue {
            host: inject.host.clone(),
            path: path.clone(),
            reason,
        };
        let raw = fs::read_to_string(&path).map_err(|err| fail(err.to_string()))?;
        let value = raw.trim();
        if value.is_empty() {
            return Err(fail("the file is empty".to_owned()));
        }
        let host = EgressHost::parse(&inject.host).map_err(|err| fail(err.to_string()))?;
        registry.register_secret(value);
        policy.inject_header(host, inject.header.clone(), value);
    }
    Ok((policy, registry))
}
