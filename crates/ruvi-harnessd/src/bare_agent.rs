//! An agent in an empty zone: no project, no tools of the harness and none of
//! the user's files. All it knows of the user's work is what it is asked.

use std::path::Path;
use std::sync::Arc;

use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use ruvi_harness_sandbox::{Sandboxes, StubGuard, ZoneASpec};

use crate::agent_home;
use crate::agents_launch::{
    HOME_ENV, LaunchError, agent_limits, path_pairs, program_of, start_backend, tool_paths,
};
use crate::backend::AgentBackend;
use crate::bare_zone::BareZone;
use crate::config_backends::BackendConfig;
use crate::sign_in::{Renewal, SignIn};

/// Where it puts what an agent may write in its home.
const MEMORY_DIR: &str = "memory";
/// Its log, which stays for when it fails.
const LOG: &str = "driver.log";

/// Its process and all it uses, until this drops.
pub(crate) struct BareAgent {
    pub backend: Box<dyn AgentBackend + Send>,
    _guard: StubGuard,
    _renewal: Option<Renewal>,
    zone: BareZone,
}

impl BareAgent {
    /// Starts the agent of `config` in `zone`, which is in `dir`. It has no
    /// login but `sign_in`.
    pub(crate) fn start(
        (id, config): (&str, &BackendConfig),
        (dir, zone): (&Path, BareZone),
        sign_in: Option<&SignIn>,
        own_program: &Path,
    ) -> Result<Self, LaunchError> {
        let memory = dir.join(MEMORY_DIR);
        ensure_private_dir(&memory)?;
        let mut home_of = agent_home::prepare(config, &zone.home, &memory)?;
        let renewal = sign_in
            .map(|sign_in| sign_in.lend(&zone.home, &mut home_of))
            .transpose()?;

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
        };
        let sandboxes = Sandboxes::new(own_program.to_path_buf());
        let (program, args) = program_of(config)?;
        let (sandbox, guard) = sandboxes.zone_a(&spec, program.as_os_str(), &args)?;
        Ok(Self {
            backend: start_backend(id, config, sandbox, &dir.join(LOG), &Arc::default()),
            _guard: guard,
            _renewal: renewal,
            zone,
        })
    }

    /// The empty directory it works in.
    pub(crate) fn work_dir(&self) -> &Path {
        &self.zone.work
    }
}

impl Drop for BareAgent {
    fn drop(&mut self) {
        let _ = self.backend.shutdown();
    }
}
