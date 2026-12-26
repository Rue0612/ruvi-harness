//! The agents' own sign-in: the provider's unmodified program keeps it in a
//! private directory that only the agents use. The harness never reads it.
//!
//! Agents see the directory read-only, so none of them can renew the login.
//! The program itself does, run here without an agent.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use ruvi_harness_sandbox::{EgressHost, EgressPolicy, RunOutcome, ZoneASpec, ZoneLauncher};

use crate::agents_launch::{HOME_ENV, LaunchError, PATH_ENV, agent_limits};
use crate::bare_zone::BareZone;

/// Holds one directory for each agent of the config, under the data directory.
const SIGN_IN_DIR: &str = "sign-in";
const AGENT_PREFIX: &str = "agent-";
/// In an agent's directory: what the program keeps, and the zone it runs in.
const KEPT_DIR: &str = "kept";
const ZONE_DIR: &str = "zone";
/// Longest a step may take. A renewal is one request.
const STEP_TIMEOUT: Duration = Duration::from_secs(60);

/// One run of the provider's program about its login.
#[derive(Clone, Copy, Debug)]
pub struct SignInStep<'a> {
    /// The program, by its full path.
    pub program: &'a Path,
    /// Its arguments.
    pub args: &'a [OsString],
    /// The only hosts it may reach.
    pub hosts: &'a [EgressHost],
    /// The variable that tells the program where to keep its login.
    pub dir_env: &'a str,
}

/// The sign-in of one agent of the config.
#[derive(Clone, Debug)]
pub struct SignIn {
    dir: PathBuf,
}

impl SignIn {
    /// The one of `agent`, a name of the config, under `data_dir`.
    #[must_use]
    pub fn new(data_dir: &Path, agent: &str) -> Self {
        // One plain name for any agent, so `..`, `../x` and `.` stay inside.
        let name = agent.replace('%', "%25").replace('/', "%2F");
        let name = format!("{AGENT_PREFIX}{name}");
        Self {
            dir: data_dir.join(SIGN_IN_DIR).join(name),
        }
    }

    /// Where the program keeps the login.
    #[must_use]
    pub fn kept(&self) -> PathBuf {
        self.dir.join(KEPT_DIR)
    }

    /// Runs `step` in a zone of its own. It can write only the login's
    /// directory and its temporary one.
    pub fn run(&self, step: &SignInStep<'_>, trampoline: &Path) -> Result<RunOutcome, LaunchError> {
        let kept = self.kept();
        ensure_private_dir(&self.dir)?;
        ensure_private_dir(&kept)?;
        let policy = EgressPolicy::new(step.hosts.iter().cloned());
        let zone = BareZone::new(&self.dir.join(ZONE_DIR), policy)?;
        let (home, dir) = (zone.home.to_string_lossy(), kept.to_string_lossy());
        let path_var = std::env::var_os(PATH_ENV);
        let spec = ZoneASpec {
            worktree: &zone.work,
            git: zone.git(),
            tmp_dir: &zone.tmp,
            proxy_socket_dir: &zone.proxy_dir,
            mcp_socket_dir: None,
            path_var: path_var.as_deref(),
            home: None,
            limits: agent_limits(),
            extra_env: &[(HOME_ENV, &home), (step.dir_env, &dir)],
            tool_paths: &[step.program],
            read_only_files: &[],
            writable_dirs: &[(&kept, &kept)],
            shimmed_programs: &[],
            hidden_dirs: &[],
            canary_env_file: None,
        };
        let launcher = ZoneLauncher::new(trampoline.to_path_buf(), path_var.as_deref());
        let program = step.program.as_os_str();
        Ok(launcher.run_zone_a(&spec, program, step.args, STEP_TIMEOUT)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_agent_name_leaves_the_directory() {
        let all = Path::new("/data").join(SIGN_IN_DIR);
        for name in ["claude", "", ".", "..", "../x", "/etc", "a/b"] {
            let kept = SignIn::new(Path::new("/data"), name).kept();
            assert_eq!(kept.parent().and_then(Path::parent), Some(all.as_path()));
            let has_parent = kept.components().any(|c| c.as_os_str() == "..");
            assert!(!has_parent, "{name}");
        }
        assert_ne!(
            SignIn::new(Path::new("/data"), "a/b").kept(),
            SignIn::new(Path::new("/data"), "a%2Fb").kept()
        );
    }
}
