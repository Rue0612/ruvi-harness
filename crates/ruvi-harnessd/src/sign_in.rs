//! The agents' own sign-in (harness ADR `0058`): the driver's `sign-in` steps
//! keep it in a private directory of the harness, with the provider's own
//! program. The harness never reads the login, and the user's stays out.
//!
//! Agents see it read-only, so none of them can renew it. The driver does,
//! run here without an agent, before each start and while an agent runs.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use ruvi_harness_sandbox::{EgressPolicy, RunStop, StubGuard, ZoneASpec, ZoneLauncher};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::agent_home::AgentHome;
use crate::agents_launch::{HOME_ENV, LaunchError, agent_limits, program_of, tool_paths};
use crate::bare_zone::BareZone;
use crate::config_backends::BackendConfig;
use crate::config_sign_in::SignInConfig;
use crate::hidden_chars::show_hidden;
use crate::sign_in_run::{Ended, follow};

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

/// Per-agent locks keyed by canonical agent sign-in directory (`sign-in/agent-<id>`).
/// Two programs must not renew the same login at once: the second would use
/// what the first already spent. Different agents use isolated directories and
/// must not block each other.
static SIGN_IN_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();

/// Returns a stable canonical key for `path`, resolving the deepest existing
/// ancestor when `path` has not been created yet.
fn lock_key(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    let mut missing = Vec::new();
    let mut current = path;
    while let Some(parent) = current.parent() {
        if let Some(name) = current.file_name() {
            missing.push(name.to_os_string());
        }
        let probe = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        if let Ok(mut canon) = fs::canonicalize(probe) {
            for part in missing.into_iter().rev() {
                canon.push(part);
            }
            return canon;
        }
        current = parent;
    }
    path.to_path_buf()
}

/// Returns the per-agent mutex for `dir`, holding the outer table lock only
/// during lookup or insertion.
fn lock_for(dir: &Path) -> Arc<Mutex<()>> {
    let key = lock_key(dir);
    let mut locks = SIGN_IN_LOCKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    Arc::clone(locks.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
}

/// Who is signed in, as the driver says.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    /// Name of the account, such as its e-mail address.
    pub name: Option<String>,
    /// Its plan.
    pub plan: Option<String>,
    /// When the user must sign in again, if the driver says it in words.
    #[serde(default, deserialize_with = "words")]
    pub ends_at: Option<String>,
}

/// A text, or nothing for any other value: how a program writes a date may
/// change, and that must not undo a sign-in.
fn words<'de, D: Deserializer<'de>>(from: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(from)? {
        Value::String(text) => Some(text),
        _ => None,
    })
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

    /// The directory where the program keeps the login.
    #[must_use]
    pub fn kept(&self) -> PathBuf {
        self.dir.join(KEPT_DIR)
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
        self.step_with(|| self.run(step))
    }

    fn step_with<F>(&self, run: F) -> Result<Option<Account>, String>
    where
        F: FnOnce() -> Result<Ended, LaunchError>,
    {
        self.check_hosts()?;
        let lock = lock_for(&self.dir);
        let _one = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let ended = run().map_err(|err| self.problem(&err.to_string()));
        self.answer(ended?)
    }

    /// Fails with what to write in the config when a site is missing there.
    pub(crate) fn check_hosts(&self) -> Result<(), String> {
        let Some(host) = self.config.missing_sign_in_host() else {
            return Ok(());
        };
        Err(format!(
            "agent `{0}` signs in at `{host}`; add it to `egress_hosts` of \
             [plugin.ruvi-harness.config.agents.{0}]",
            self.agent
        ))
    }

    /// `why`, which may come from the driver and so isn't trusted, for the user.
    pub(crate) fn problem(&self, why: &str) -> String {
        let why: String = show_hidden(why.trim()).chars().take(MAX_SHOWN).collect();
        format!("sign-in of agent `{}`: {why}", self.agent)
    }

    /// Who is signed in after a step that ended so.
    pub(crate) fn answer(&self, ended: Ended) -> Result<Option<Account>, String> {
        let last = match ended {
            Ended::Well(last) => last,
            Ended::Badly(why) => return Err(self.problem(&why)),
            Ended::TimedOut => return Err(self.problem("the driver took too long")),
            Ended::Cancelled => return Err(self.problem("cancelled")),
        };
        let answer = serde_json::from_str::<Answer>(&last)
            .map_err(|_| self.problem("the driver did not say who is signed in"))?;
        Ok(answer.account.map(Account::shown))
    }

    fn run(&self, step: &str) -> Result<Ended, LaunchError> {
        let zone = self.zone(ZONE_DIR)?;
        let (command, _guard) = self.command(step, &zone, None)?;
        Ok(follow(
            command,
            STEP_TIMEOUT,
            &RunStop::default(),
            &mut |_| {},
        )?)
    }

    /// An empty zone named `name`, which reaches the agent's sites.
    pub(crate) fn zone(&self, name: &str) -> Result<BareZone, LaunchError> {
        ensure_private_dir(&self.dir)?;
        ensure_private_dir(&self.kept())?;
        let hosts = self.config.parsed_hosts(&self.agent);
        let hosts = hosts.map_err(|err| LaunchError::SignIn(err.to_string()))?;
        BareZone::new(&self.dir.join(name), EgressPolicy::new(hosts))
    }

    /// The driver's `step` in `zone`. It can write only the login's directory
    /// and its temporary one. `callback` is where the zone leaves the socket
    /// that reaches its ports.
    pub(crate) fn command(
        &self,
        step: &str,
        zone: &BareZone,
        callback: Option<&Path>,
    ) -> Result<(Command, StubGuard), LaunchError> {
        let kept = self.kept();
        let (home, dir) = (zone.home.to_string_lossy(), kept.to_string_lossy());
        let mut env: Vec<(&str, &str)> = vec![(HOME_ENV, &home), (&self.place.dir_env, &dir)];
        let set = self.config.env.iter();
        env.extend(set.map(|(key, value)| (key.as_str(), value.as_str())));
        let tools = tool_paths(&self.config);
        let tools: Vec<&Path> = tools.iter().map(PathBuf::as_path).collect();
        let path_var = self.config.search_path();
        let spec = ZoneASpec {
            worktree: &zone.work,
            git: zone.git(),
            tmp_dir: &zone.tmp,
            proxy_socket_dir: &zone.proxy_dir,
            mcp_socket_dir: None,
            callback_dir: callback,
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
        let (program, mut args) = program_of(&self.config);
        args.extend([SIGN_IN_COMMAND, step].map(OsString::from));
        Ok(launcher.zone_a_command(&spec, program.as_os_str(), &args)?)
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Gives an agent the login, read-only, and renews it while the agent
    /// runs. `home` is the agent's, still to be mounted.
    pub(crate) fn lend(&self, home: &Path, mounts: &mut AgentHome) -> Result<Renewal, LaunchError> {
        let account = self.account().map_err(LaunchError::SignIn)?;
        if account.is_none() {
            return Err(LaunchError::NotSignedIn(self.agent.clone()));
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
#[path = "sign_in_tests.rs"]
mod tests;
