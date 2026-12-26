//! The agents' own sign-in (harness ADR `0056`): the driver's `sign-in` steps
//! keep it in a private directory of the harness, with the provider's own
//! program. The harness never reads the login, and the user's stays out.
//!
//! Agents see it read-only, so none of them can renew it. The driver does,
//! run here without an agent, before each start and while an agent runs.

use std::ffi::OsString;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use ruvi_harness_sandbox::{EgressPolicy, RunOutcome, ZoneASpec, ZoneLauncher};
use serde::{Deserialize, Serialize};

use crate::agent_home::AgentHome;
use crate::agents_launch::{HOME_ENV, LaunchError, PATH_ENV, agent_limits, tool_paths};
use crate::bare_zone::BareZone;
use crate::config_backends::{BackendConfig, expand_home};
use crate::config_sign_in::SignInConfig;
use crate::hidden_chars::show_hidden;

/// Holds one directory for each agent of the config, under the data directory.
const SIGN_IN_DIR: &str = "sign-in";
const AGENT_PREFIX: &str = "agent-";
/// In an agent's directory: what the program keeps, and the zone it runs in.
const KEPT_DIR: &str = "kept";
const ZONE_DIR: &str = "zone";
/// The driver's command for all of this, and its steps.
const SIGN_IN_COMMAND: &str = "sign-in";
const STATUS: &str = "status";
const END: &str = "end";
/// Longest a step may take. A renewal is one request.
const STEP_TIMEOUT: Duration = Duration::from_secs(60);
/// How often a login is looked at while an agent runs. Claude Code renews it
/// in its last five minutes or so, and a look costs under 0.1 s.
const RENEW_EVERY: Duration = Duration::from_secs(120);
/// Most characters shown of what the driver says.
const MAX_SHOWN: usize = 300;

/// Two programs must not renew the same login at once: the second would use
/// what the first already spent.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Who is signed in, as the driver says.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    /// Name of the account, such as its e-mail address.
    pub name: Option<String>,
    /// Its plan.
    pub plan: Option<String>,
    /// When the user must sign in again.
    pub ends_at: Option<String>,
}

/// The last line of a step.
#[derive(Deserialize)]
struct Answer {
    account: Option<Account>,
}

/// The sign-in of one agent of the config.
#[derive(Clone, Debug)]
pub struct SignIn {
    agent: String,
    config: BackendConfig,
    place: SignInConfig,
    dir: PathBuf,
    trampoline: PathBuf,
}

/// Renews a login until it is dropped.
#[derive(Debug)]
pub(crate) struct Renewal(#[expect(dead_code, reason = "dropping it ends the thread")] Sender<()>);

impl SignIn {
    /// The one of `agent`, a name of the config, if its driver has one and
    /// the user placed no login by hand.
    #[must_use]
    pub fn new(
        data_dir: &Path,
        agent: &str,
        config: &BackendConfig,
        trampoline: &Path,
    ) -> Option<Self> {
        Some(Self {
            agent: agent.to_owned(),
            config: config.clone(),
            place: config.sign_in.clone()?,
            dir: data_dir.join(SIGN_IN_DIR).join(dir_name(agent)),
            trampoline: trampoline.to_path_buf(),
        })
    }

    /// Who is signed in. The program renews a login that is about to end.
    ///
    /// # Errors
    /// The driver can't run, or fails.
    pub fn account(&self) -> Result<Option<Account>, String> {
        self.step(STATUS)
    }

    /// Signs out.
    ///
    /// # Errors
    /// The driver can't run or fails, or someone is still signed in.
    pub fn end(&self) -> Result<(), String> {
        match self.step(END)? {
            None => Ok(()),
            Some(_) => Err(format!("agent `{}` is still signed in", self.agent)),
        }
    }

    fn step(&self, step: &str) -> Result<Option<Account>, String> {
        if let Some(host) = self.config.missing_sign_in_host() {
            return Err(format!(
                "agent `{0}` signs in at `{host}`; add it to `egress_hosts` of \
                 [plugin.ruvi-harness.config.agents.{0}]",
                self.agent
            ));
        }
        let outcome = {
            let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
            self.run(step).map_err(|err| err.to_string())?
        };
        let fail = |why: &str| {
            // The driver wrote it, so it isn't trusted.
            let why: String = show_hidden(why.trim()).chars().take(MAX_SHOWN).collect();
            format!("sign-in of agent `{}`: {why}", self.agent)
        };
        if outcome.timed_out {
            return Err(fail("the driver took too long"));
        }
        if outcome.exit_code != Some(0) {
            return Err(fail(&String::from_utf8_lossy(&outcome.stderr)));
        }
        let text = String::from_utf8_lossy(&outcome.stdout);
        let answer = text.lines().last().map(serde_json::from_str::<Answer>);
        let Some(Ok(answer)) = answer else {
            return Err(fail("the driver did not say who is signed in"));
        };
        Ok(answer.account.map(Account::shown))
    }

    /// Runs one of the driver's steps in a zone of its own. It can write only
    /// the login's directory and its temporary one.
    fn run(&self, step: &str) -> Result<RunOutcome, LaunchError> {
        let kept = self.kept();
        ensure_private_dir(&self.dir)?;
        ensure_private_dir(&kept)?;
        let hosts = self.config.parsed_hosts(&self.agent);
        let hosts = hosts.map_err(|err| LaunchError::SignIn(err.to_string()))?;
        let zone = BareZone::new(&self.dir.join(ZONE_DIR), EgressPolicy::new(hosts))?;
        let (home, dir) = (zone.home.to_string_lossy(), kept.to_string_lossy());
        let mut env: Vec<(&str, &str)> = vec![(HOME_ENV, &home), (&self.place.dir_env, &dir)];
        let set = self.config.env.iter();
        env.extend(set.map(|(key, value)| (key.as_str(), value.as_str())));
        let tools = tool_paths(&self.config);
        let tools: Vec<&Path> = tools.iter().map(PathBuf::as_path).collect();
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
            extra_env: &env,
            tool_paths: &tools,
            read_only_files: &[],
            writable_dirs: &[(&kept, &kept)],
            shimmed_programs: &[],
            hidden_dirs: &[],
            canary_env_file: None,
        };
        let launcher = ZoneLauncher::new(self.trampoline.clone(), path_var.as_deref());
        let program = expand_home(&self.config.command[0]);
        let args: Vec<OsString> = self.config.command[1..]
            .iter()
            .map(String::as_str)
            .chain([SIGN_IN_COMMAND, step])
            .map(OsString::from)
            .collect();
        Ok(launcher.run_zone_a(&spec, program.as_os_str(), &args, STEP_TIMEOUT)?)
    }

    fn kept(&self) -> PathBuf {
        self.dir.join(KEPT_DIR)
    }

    /// Gives an agent the login, read-only, and renews it while the agent
    /// runs. `home` is the agent's, still to be mounted.
    pub(crate) fn lend(&self, home: &Path, mounts: &mut AgentHome) -> Result<Renewal, LaunchError> {
        let account = self.account().map_err(LaunchError::SignIn)?;
        if account.is_none() {
            let problem = format!("agent `{}` is not signed in", self.agent);
            return Err(LaunchError::SignIn(problem));
        }
        // The whole directory: a renewal replaces the file, and a mount of
        // the file alone would keep showing the old one.
        let kept = self.kept();
        let link = home.join(&self.place.target);
        link.parent().map_or(Ok(()), ensure_private_dir)?;
        symlink(kept.join(&self.place.file), &link)
            .map_err(|err| LaunchError::HomeFile(link, err))?;
        mounts.read_only.push((kept.clone(), kept));
        Ok(self.keep_renewed())
    }

    fn keep_renewed(&self) -> Renewal {
        let (running, ended) = mpsc::channel();
        let this = self.clone();
        thread::spawn(move || {
            while ended.recv_timeout(RENEW_EVERY) == Err(RecvTimeoutError::Timeout) {
                if let Err(problem) = this.account() {
                    eprintln!("ruvi-harnessd: {problem}");
                }
            }
        });
        Renewal(running)
    }
}

impl Account {
    /// With what the driver wrote made safe to show.
    fn shown(self) -> Self {
        let safe = |text: Option<String>| {
            text.map(|text| show_hidden(&text).chars().take(MAX_SHOWN).collect())
        };
        Self {
            name: safe(self.name),
            plan: safe(self.plan),
            ends_at: safe(self.ends_at),
        }
    }
}

/// One plain name for any agent, so `..`, `../x` and `.` stay inside.
fn dir_name(agent: &str) -> String {
    let name = agent.replace('%', "%25").replace('/', "%2F");
    format!("{AGENT_PREFIX}{name}")
}

#[cfg(test)]
mod tests {
    use std::path::Component;

    use super::*;

    #[test]
    fn no_agent_name_leaves_the_directory() {
        for name in ["claude", "", ".", "..", "../x", "/etc", "a/b"] {
            let dir = dir_name(name);
            let mut parts = Path::new(&dir).components();
            assert!(matches!(parts.next(), Some(Component::Normal(_))), "{name}");
            assert_eq!(parts.next(), None, "{name}");
        }
        assert_ne!(dir_name("a/b"), dir_name("a%2Fb"));
    }
}
