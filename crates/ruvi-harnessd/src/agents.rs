//! Running agents: each one is a backend process in Zone A, in its own git
//! worktree, behind its own egress proxy (harness ADR `0003`).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ruvi_harness_sandbox::{
    CanaryRegistry, DEFAULT_CONSOLE_FSIZE_BYTES, DEFAULT_CONSOLE_NOFILE, DEFAULT_PROXY_SOCKET_NAME,
    EgressHost, EgressPolicy, EgressProxyServer, MCP_SOCKET_NAME, ResourceLimits, StubGuard,
    ZoneASpec, ZoneLauncher,
};
use serde::Serialize;

use crate::agent_diagnostics::EditorDiagnostics;
use crate::agent_mcp::AgentMcpServer;
use crate::agent_mcp_service::AgentToolService;
use crate::agent_shell_cargo::TurnMode;
use crate::agent_stats::AgentStats;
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

/// Directory under the daemon data dir holding one directory per agent.
pub const AGENTS_DIR: &str = "agents";
/// Per-agent directory holding only its `proxy.sock`.
const PROXY_DIR: &str = "proxy";
/// Per-agent directory holding only its MCP socket.
const MCP_DIR: &str = "mcp";
/// Per-agent private `TMPDIR`.
const TMP_DIR: &str = "tmp";
/// The agent's private home, inside its `TMPDIR`.
const HOME_DIR: &str = "home";
/// File receiving the agent process's stderr.
pub const AGENT_LOG: &str = "agent.log";
/// Environment variable naming the agent's home.
const HOME_ENV: &str = "HOME";
/// Environment variable naming the executable search path.
const PATH_ENV: &str = "PATH";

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
struct ZoneResources {
    proxy: EgressProxyServer,
    mcp: AgentMcpServer,
    _guard: StubGuard,
    agent_dir: PathBuf,
}

/// One running agent.
pub struct AgentSlot {
    /// What the agent is.
    pub info: AgentInfo,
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
    /// The editor diagnostics of the current turn, read by `lsp_diagnostics`.
    pub editor_diagnostics: Arc<EditorDiagnostics>,
    /// The task's flight recorder.
    pub stats: Arc<AgentStats>,
    /// Secrets and canaries the agent's proxy watches for.
    pub secrets: Arc<CanaryRegistry>,
    turns: AtomicU64,
    spend: Mutex<AgentSpend>,
    resources: Mutex<Option<ZoneResources>>,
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
    let proxy_dir = agent_dir.join(PROXY_DIR);
    let tmp_dir = agent_dir.join(TMP_DIR);
    let home = tmp_dir.join(HOME_DIR);
    fs::create_dir_all(&home)?;
    fs::create_dir_all(&proxy_dir)?;
    let read_only = place_home_files(config, &home)?;

    let mcp_dir = agent_dir.join(MCP_DIR);
    let (proxy, mcp, secrets) = start_servers(input, &proxy_dir, &mcp_dir)?;

    let path_var = std::env::var_os(PATH_ENV);
    let tools: Vec<PathBuf> = tool_paths(config);
    let tool_refs: Vec<&Path> = tools.iter().map(PathBuf::as_path).collect();
    let ro_refs: Vec<(&Path, &Path)> = read_only
        .iter()
        .map(|(s, d)| (s.as_path(), d.as_path()))
        .collect();
    let helper_dir = shim::git_helper_dir(path_var.as_deref())?;
    let home_str = home.to_string_lossy().into_owned();
    let mut env: Vec<(&str, &str)> = vec![(HOME_ENV, home_str.as_str())];
    env.extend(config.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let spec = ZoneASpec {
        worktree: &worktree.path,
        git_common_dir: input.git_common_dir,
        tmp_dir: &tmp_dir,
        proxy_socket_dir: &proxy_dir,
        mcp_socket_dir: Some(&mcp_dir),
        path_var: path_var.as_deref(),
        home: None,
        limits: agent_limits(),
        extra_env: &env,
        tool_paths: &tool_refs,
        read_only_files: &ro_refs,
        shimmed_programs: shim::SHIMMED_PROGRAMS,
        hidden_dirs: &helper_dir.as_deref().into_iter().collect::<Vec<_>>(),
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

/// Starts the agent's egress proxy in `proxy_dir` and its MCP socket in
/// `mcp_dir`, each a private directory with one socket.
fn start_servers(
    input: &LaunchInputs<'_>,
    proxy_dir: &Path,
    mcp_dir: &Path,
) -> Result<(EgressProxyServer, AgentMcpServer, Arc<CanaryRegistry>), LaunchError> {
    let (policy, registry) = egress_policy(input.backend_id, input.config)?;
    let registry = Arc::new(registry);
    let proxy = EgressProxyServer::start(
        proxy_dir.join(DEFAULT_PROXY_SOCKET_NAME),
        policy,
        Arc::clone(&registry),
        None,
    )?;
    let mcp = AgentMcpServer::start(
        mcp_dir.join(MCP_SOCKET_NAME),
        &input.worktree.id,
        Arc::clone(&input.mcp_service),
    )?;
    Ok((proxy, mcp, registry))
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

/// Copies or prepares each home file; returns the read-only mounts.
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
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| {
                if file.copy {
                    fs::copy(&source, &dest).map(drop)
                } else {
                    fs::metadata(&source)?;
                    // The mount point must exist before `bwrap` binds over it.
                    fs::write(&dest, b"")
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
