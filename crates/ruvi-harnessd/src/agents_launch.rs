//! Zone A agent launch: prepares the agent's directories, starts its egress
//! proxy and MCP socket, spawns the backend inside `bwrap` + Landlock, and
//! opens the provider session.

use std::ffi::OsString;
use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ruvi_harness_sandbox::{
    CanaryRegistry, DEFAULT_CONSOLE_FSIZE_BYTES, DEFAULT_CONSOLE_NOFILE, DEFAULT_PROXY_SOCKET_NAME,
    EgressHost, EgressPolicy, EgressProxyServer, KillSwitchCallback, MCP_SOCKET_NAME,
    ResourceLimits, ScanVerdict, ZoneASpec, ZoneLauncher, write_canary_env_file,
};

use crate::agent_diagnostics::EditorDiagnostics;
use crate::agent_mcp::AgentMcpServer;
use crate::agent_mcp_service::AgentToolService;
use crate::agent_shell_cargo::TurnMode;
use crate::agent_stats::AgentStats;
use crate::agent_turn_asks::TurnAsks;
use crate::agents::{AGENT_LOG, AgentInfo, AgentSlot, ZoneResources};
use crate::backend::acp::AcpBackend;
use crate::backend::driver::DriverBackend;
use crate::backend::mcp_server::McpServerSpec;
use crate::backend::{
    AgentBackend, BackendCapabilities, BackendKind, CancelHandle, SessionOpenRequest,
};
use crate::config_backends::{BackendConfig, expand_home};
use crate::shim;
use crate::spend::AgentSpend;
use crate::worktrees::AgentWorktree;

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
const HOME_ENV: &str = "HOME";
/// Environment variable naming the executable search path.
const PATH_ENV: &str = "PATH";
/// Owner-only permissions for per-agent directories (`agent_dir`, `tmp`,
/// `home`, `proxy`, `mcp`).
const PRIVATE_DIR_MODE: u32 = 0o700;
/// Owner-only permissions for copied agent home/auth files.
const PRIVATE_FILE_MODE: u32 = 0o600;

/// Everything [`launch`] needs that the supervisor already resolved.
pub struct LaunchInputs<'a> {
    /// Backend id.
    pub backend_id: &'a str,
    /// Backend table from trusted config (already validated).
    pub config: &'a BackendConfig,
    /// The fresh worktree the agent works in.
    pub worktree: &'a AgentWorktree,
    /// Repository root.
    pub repo_root: &'a Path,
    /// Shared git directory, mounted read-only.
    pub git_common_dir: &'a Path,
    /// This agent's directory (created empty by [`launch`]).
    pub agent_dir: PathBuf,
    /// The `sandbox-exec` trampoline (`ruvi-harnessd` itself).
    pub trampoline: &'a Path,
    /// Quota lease taken for this agent.
    pub lease_id: u64,
    /// MCP tools served to this agent on its own socket.
    pub mcp_service: Arc<dyn AgentToolService>,
    /// The current turn's execution mode, shared with those tools.
    pub turn_mode: Arc<TurnMode>,
    /// Where those tools ask the user of the current turn.
    pub asks: Arc<TurnAsks>,
    /// The current turn's editor diagnostics, shared with those tools.
    pub editor_diagnostics: Arc<EditorDiagnostics>,
    /// The task's flight recorder.
    pub stats: Arc<AgentStats>,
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
fn start_backend(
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
    let _ = fs::remove_dir_all(&agent_dir);
    let dirs = prepare_agent_dirs(&agent_dir)?;
    let read_only = place_home_files(config, &dirs.home)?;

    let kill_target: Arc<Mutex<Option<CancelHandle>>> = Arc::new(Mutex::new(None));
    let (proxy, mcp, secrets, canary_env) =
        start_servers(input, &agent_dir, &dirs, Arc::clone(&kill_target))?;

    let path_var = std::env::var_os(PATH_ENV);
    let tools: Vec<PathBuf> = tool_paths(config);
    let tool_refs: Vec<&Path> = tools.iter().map(PathBuf::as_path).collect();
    let ro_refs: Vec<(&Path, &Path)> = read_only
        .iter()
        .map(|(s, d)| (s.as_path(), d.as_path()))
        .collect();
    let helper_dir = shim::git_helper_dir(path_var.as_deref())?;
    let home_str = dirs.home.to_string_lossy().into_owned();
    let mut env: Vec<(&str, &str)> = vec![(HOME_ENV, home_str.as_str())];
    env.extend(config.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let spec = ZoneASpec {
        worktree: &worktree.path,
        git_common_dir: input.git_common_dir,
        tmp_dir: &dirs.tmp_dir,
        proxy_socket_dir: &dirs.proxy_dir,
        mcp_socket_dir: Some(&dirs.mcp_dir),
        path_var: path_var.as_deref(),
        home: None,
        limits: agent_limits(),
        extra_env: &env,
        tool_paths: &tool_refs,
        read_only_files: &ro_refs,
        shimmed_programs: shim::SHIMMED_PROGRAMS,
        hidden_dirs: &helper_dir.as_deref().into_iter().collect::<Vec<_>>(),
        canary_env_file: canary_env.as_deref(),
    };
    let launcher = ZoneLauncher::new(input.trampoline.to_path_buf(), path_var.as_deref());
    let program = expand_home(&config.command[0]);
    let args: Vec<OsString> = config.command[1..].iter().map(OsString::from).collect();
    let (command, guard) = launcher.zone_a_command(&spec, program.as_os_str(), &args)?;

    let log = agent_dir.join(AGENT_LOG);
    let mut backend = start_backend(backend_id, config, command, &log);
    let caps = backend.initialize()?;
    let session = backend.open_session(&SessionOpenRequest {
        task_id: worktree.id.clone(),
        cwd: worktree.path.clone(),
        model: None,
        resume_session_id: None,
        capsule_context: None,
        mcp_servers: harness_mcp_servers(input.trampoline),
    })?;
    let cancel = backend.cancel_handle(&session.session_id)?;
    *kill_target.lock().unwrap_or_else(PoisonError::into_inner) = Some(cancel.clone());
    if proxy.is_killed() {
        let _ = cancel.send();
        cancel.close_transport();
    }
    let info = AgentInfo {
        id: worktree.id.clone(),
        backend: backend_id.to_owned(),
        repo_root: input.repo_root.to_path_buf(),
        worktree: worktree.path.clone(),
        branch: worktree.branch.clone(),
        session_id: session.session_id,
        log,
    };
    let slot = AgentSlot {
        info,
        backend: Mutex::new(backend),
        cancel,
        lease_id: input.lease_id,
        permission_timeout: Duration::from_secs(config.permission_timeout_secs),
        turn_mode: Arc::clone(&input.turn_mode),
        asks: Arc::clone(&input.asks),
        editor_diagnostics: Arc::clone(&input.editor_diagnostics),
        stats: Arc::clone(&input.stats),
        secrets,
        turns: AtomicU64::new(0),
        spend: Mutex::new(AgentSpend::new(
            &worktree.id,
            backend_id,
            config.spend_cap(),
        )),
        resources: Mutex::new(Some(ZoneResources {
            proxy,
            mcp,
            _guard: guard,
            agent_dir,
        })),
    };
    Ok((slot, caps))
}

fn prepare_agent_dirs(agent_dir: &Path) -> io::Result<AgentDirs> {
    let proxy_dir = agent_dir.join(PROXY_DIR);
    let mcp_dir = agent_dir.join(MCP_DIR);
    let tmp_dir = agent_dir.join(TMP_DIR);
    let home = tmp_dir.join(HOME_DIR);
    for dir in [agent_dir, &tmp_dir, &home, &proxy_dir, &mcp_dir] {
        ensure_private_dir(dir)?;
    }
    Ok(AgentDirs {
        proxy_dir,
        mcp_dir,
        tmp_dir,
        home,
    })
}

fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing symlink or non-directory for agent directory",
                ));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true).mode(PRIVATE_DIR_MODE);
            builder.create(dir)?;
            let meta = fs::symlink_metadata(dir)?;
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing symlink or non-directory for agent directory",
                ));
            }
        }
        Err(err) => return Err(err),
    }
    fs::set_permissions(dir, Permissions::from_mode(PRIVATE_DIR_MODE))
}

/// Starts the agent's egress proxy in `proxy_dir` and its MCP socket in
/// `mcp_dir`, each a private directory with one socket, and generates the
/// canary `.env` overlay when the worktree contains `.env`.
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
    let canary_env = prepare_canary_env(&input.worktree.path, agent_dir, &mut registry)?;
    let registry = Arc::new(registry);
    let on_kill = build_kill_switch_callback(input.worktree.id.clone(), kill_target);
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
            write_canary_env_file(&source_env, &dest, registry)?;
            Ok(Some(dest))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(LaunchError::Io(err)),
    }
}

/// Returns a synchronous proxy kill-switch callback that cancels and closes
/// the agent backend transport when a canary or secret exfiltration trips.
fn build_kill_switch_callback(
    agent_id: String,
    kill_target: Arc<Mutex<Option<CancelHandle>>>,
) -> KillSwitchCallback {
    Arc::new(move |verdict| {
        eprintln!(
            "ruvi-harnessd: security kill-switch triggered for agent `{agent_id}`: {}",
            verdict_summary(verdict)
        );
        if let Some(cancel) = kill_target
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            let _ = cancel.send();
            if matches!(
                verdict,
                ScanVerdict::CanaryTriggered { .. } | ScanVerdict::RegisteredSecret
            ) {
                cancel.close_transport();
            }
        }
    })
}

fn verdict_summary(verdict: &ScanVerdict) -> &'static str {
    match verdict {
        ScanVerdict::Clean => "clean",
        ScanVerdict::CanaryTriggered { .. } => "canary token exfiltration",
        ScanVerdict::RegisteredSecret => "registered secret exfiltration",
        ScanVerdict::SecretPattern { kind } => kind,
    }
}

/// The daemon-generated MCP server list for an agent: the in-zone bridge to
/// its own socket. Fails closed: without a usable bridge the agent starts
/// with no MCP server at all, never with another one, and the log says why.
fn harness_mcp_servers(trampoline: &Path) -> Vec<McpServerSpec> {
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
const fn agent_limits() -> ResourceLimits {
    ResourceLimits {
        cpu_secs: None,
        fsize_bytes: Some(DEFAULT_CONSOLE_FSIZE_BYTES),
        nofile: Some(DEFAULT_CONSOLE_NOFILE),
        address_space_bytes: None,
    }
}

/// Configured tool paths plus the directory of the program itself.
fn tool_paths(config: &BackendConfig) -> Vec<PathBuf> {
    let mut tools: Vec<PathBuf> = config.tool_paths.iter().map(|p| expand_home(p)).collect();
    let program = expand_home(&config.command[0]);
    if let Some(dir) = program.parent().filter(|_| program.is_absolute()) {
        tools.push(dir.to_path_buf());
    }
    tools
}

/// Copies or prepares each home file with owner-only permissions; returns the
/// read-only mounts.
fn place_home_files(
    config: &BackendConfig,
    home: &Path,
) -> Result<Vec<(PathBuf, PathBuf)>, LaunchError> {
    let mut read_only = Vec::new();
    for file in &config.home_files {
        let source = expand_home(&file.source);
        let dest = home.join(&file.target);
        let placed = dest
            .parent()
            .map_or(Ok(()), ensure_private_dir)
            .and_then(|()| {
                if file.copy {
                    fs::copy(&source, &dest)?;
                    fs::set_permissions(&dest, Permissions::from_mode(PRIVATE_FILE_MODE))
                } else {
                    fs::metadata(&source)?;
                    // The mount point must exist before `bwrap` binds over it.
                    let mut opts = fs::OpenOptions::new();
                    opts.write(true)
                        .create(true)
                        .truncate(true)
                        .mode(PRIVATE_FILE_MODE);
                    opts.open(&dest).map(drop)
                }
            });
        placed.map_err(|err| LaunchError::HomeFile(source.clone(), err))?;
        if !file.copy {
            read_only.push((source, dest));
        }
    }
    Ok(read_only)
}

/// The allowlist and injected headers; each header value is registered as a
/// secret, so the proxy's scanner trips if the agent ever sends it.
fn egress_policy(
    backend_id: &str,
    config: &BackendConfig,
) -> Result<(EgressPolicy, CanaryRegistry), LaunchError> {
    let hosts = config
        .parsed_hosts(backend_id)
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
