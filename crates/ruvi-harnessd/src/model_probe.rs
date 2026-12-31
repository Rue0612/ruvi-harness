//! The models of an agent that never ran (decision `0042`): its driver starts
//! only to say which it has. That needs no login and no model call, so it gets
//! an empty directory, no network, no tools of the harness and none of the
//! user's files.

use std::path::Path;
use std::sync::Arc;

use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use ruvi_harness_sandbox::{EgressPolicy, Sandboxes, ZoneASpec};

use crate::agent_home;
use crate::agents_launch::{
    HOME_ENV, LaunchError, agent_limits, path_pairs, program_of, start_backend, tool_paths,
};
use crate::backend::ModelDescriptor;
use crate::bare_zone::BareZone;
use crate::config_backends::BackendConfig;

/// The probe's directory under the data directory, remade each time.
const PROBE_DIR: &str = "model-probe";
/// Where it puts what an agent may write in its home.
const MEMORY_DIR: &str = "memory";
/// The probe's log, which stays for when it fails.
const LOG: &str = "driver.log";

/// The models that the driver of `config` says it has.
pub(crate) fn models_of(
    backend_id: &str,
    config: &BackendConfig,
    data_dir: &Path,
    own_program: &Path,
) -> Result<Vec<ModelDescriptor>, LaunchError> {
    let dir = data_dir.join(PROBE_DIR);
    // The sandbox wants a proxy. This one lets nothing through.
    let zone = BareZone::new(&dir, EgressPolicy::new([]))?;
    let memory = dir.join(MEMORY_DIR);
    ensure_private_dir(&memory)?;
    // Its login stays out.
    let home_of = agent_home::prepare(config, &zone.home, &memory)?;

    let path_var = config.search_path();
    let tools = tool_paths(config);
    let tool_refs: Vec<&Path> = tools.iter().map(std::path::PathBuf::as_path).collect();
    let home_str = zone.home.to_string_lossy().into_owned();
    let mut env: Vec<(&str, &str)> = vec![(HOME_ENV, home_str.as_str())];
    env.extend(config.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let spec = ZoneASpec {
        read_only_worktree: false,
        worktree: &zone.work,
        git: zone.git(),
        tmp_dir: &zone.tmp,
        proxy_socket_dir: &zone.proxy_dir,
        mcp_socket_dir: None,
        callback_dir: None,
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
        secret_index: None,
    };
    let sandboxes = Sandboxes::new(own_program.to_path_buf());
    let (program, args) = program_of(config)?;
    let (sandbox, _guard) = sandboxes.zone_a(&spec, program.as_os_str(), &args)?;

    let mut backend = start_backend(backend_id, config, sandbox, &dir.join(LOG), &Arc::default());
    let answered = backend.initialize();
    let _ = backend.shutdown();
    Ok(answered?.models)
}
