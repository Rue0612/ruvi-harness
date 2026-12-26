//! The models of an agent that never ran (decision `0042`): its driver starts
//! only to say which it has. That needs no login and no model call, so it gets
//! an empty directory, no network, no tools of the harness and none of the
//! user's files.

use std::ffi::OsString;
use std::fs;
use std::path::Path;

use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use ruvi_harness_sandbox::{
    CanaryRegistry, DEFAULT_PROXY_SOCKET_NAME, EgressPolicy, EgressProxyServer, ZoneASpec, ZoneGit,
    ZoneLauncher,
};

use crate::agent_home;
use crate::agents_launch::{
    HOME_ENV, LaunchError, PATH_ENV, agent_limits, path_pairs, start_backend, tool_paths,
};
use crate::config_backends::{BackendConfig, expand_home};

/// The probe's directory under the data directory, remade each time.
const PROBE_DIR: &str = "model-probe";
/// Its parts.
const WORK_DIR: &str = "work";
const GIT_DIR: &str = "git";
const PROXY_DIR: &str = "proxy";
const TMP_DIR: &str = "tmp";
const HOME_DIR: &str = "home";
const MEMORY_DIR: &str = "memory";
/// The probe's log, which stays for when it fails.
const LOG: &str = "driver.log";
/// What the worktree's `.git` names: there is no repository.
const NO_GIT_LINK: &str = "/dev/null";

/// The models that the driver of `config` says it has.
pub(crate) fn models_of(
    backend_id: &str,
    config: &BackendConfig,
    data_dir: &Path,
    trampoline: &Path,
) -> Result<Vec<String>, LaunchError> {
    let dir = data_dir.join(PROBE_DIR);
    let _ = fs::remove_dir_all(&dir);
    let [work, git, proxy_dir, tmp, memory] =
        [WORK_DIR, GIT_DIR, PROXY_DIR, TMP_DIR, MEMORY_DIR].map(|name| dir.join(name));
    let home = tmp.join(HOME_DIR);
    for path in [&dir, &work, &git, &proxy_dir, &tmp, &home, &memory] {
        ensure_private_dir(path)?;
    }
    // Its login and every other file of the user stay out.
    let mut bare = config.clone();
    bare.home_files.clear();
    let home_of = agent_home::prepare(&bare, &home, &memory)?;
    // The sandbox wants a proxy. This one lets nothing through.
    let _proxy = EgressProxyServer::start(
        proxy_dir.join(DEFAULT_PROXY_SOCKET_NAME),
        EgressPolicy::new([]),
        std::sync::Arc::new(CanaryRegistry::new()),
        None,
    )?;

    let path_var = std::env::var_os(PATH_ENV);
    let tools = tool_paths(config);
    let tool_refs: Vec<&Path> = tools.iter().map(std::path::PathBuf::as_path).collect();
    let home_str = home.to_string_lossy().into_owned();
    let mut env: Vec<(&str, &str)> = vec![(HOME_ENV, home_str.as_str())];
    env.extend(config.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let spec = ZoneASpec {
        worktree: &work,
        git: ZoneGit {
            dir: &git,
            link: Path::new(NO_GIT_LINK),
        },
        tmp_dir: &tmp,
        proxy_socket_dir: &proxy_dir,
        mcp_socket_dir: None,
        path_var: path_var.as_deref(),
        home: None,
        limits: agent_limits(),
        extra_env: &env,
        tool_paths: &tool_refs,
        read_only_files: &path_pairs(&home_of.read_only),
        writable_dirs: &path_pairs(&home_of.writable),
        shimmed_programs: &[],
        hidden_dirs: &[],
        canary_env_file: None,
    };
    let launcher = ZoneLauncher::new(trampoline.to_path_buf(), path_var.as_deref());
    let program = expand_home(&config.command[0]);
    let args: Vec<OsString> = config.command[1..].iter().map(OsString::from).collect();
    let (command, _guard) = launcher.zone_a_command(&spec, program.as_os_str(), &args)?;

    let mut backend = start_backend(backend_id, config, command, &dir.join(LOG));
    let answered = backend.initialize();
    let _ = backend.shutdown();
    Ok(answered?.models.into_iter().map(|model| model.id).collect())
}
