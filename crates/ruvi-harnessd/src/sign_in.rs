//! The agents' own sign-in (harness ADR `0058`): the driver's `sign-in` steps
//! keep it in a private directory of the harness, with the provider's own
//! program. The harness never reads the login, and the user's stays out.
//!
//! Agents see it read-only, so none of them can renew it. The driver does,
//! run here without an agent, before each start and while an agent runs.

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use ruvi_harness_sandbox::{EgressPolicy, RunStop, Sandbox, Sandboxes, StubGuard, ZoneASpec};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::agent_home::AgentHome;
use crate::agents_launch::{HOME_ENV, LaunchError, agent_limits, program_of, tool_paths};
use crate::bare_zone::BareZone;
use crate::config_backends::BackendConfig;
use crate::config_sign_in::SignInConfig;
use crate::file_lock::{FileLock, FileLockError};
use crate::hidden_chars::show_hidden;
use crate::lifetime::{Busy, Kind, Lifetime};
use crate::shared::SharedDir;
use crate::sign_in_new::{clear_new, settle};
use crate::sign_in_run::{Ended, follow};

/// Holds one directory for each agent of the config, in the shared folder and
/// in the service's own.
const SIGN_IN_DIR: &str = "sign-in";
const AGENT_PREFIX: &str = "agent-";
/// In an agent's directories: what the program keeps, which is shared, and
/// the zone it runs in, which is not.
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

/// Longest wait for the step of somebody else on the same login. Several may
/// wait.
const LONGEST_WAIT: Duration = Duration::from_secs(3 * 60);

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

/// Why nothing was done with a login.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum SignInError {
    /// The daemon ends. The next one does it.
    #[error("the harness's service restarts: try again in a moment")]
    Leaves,
    /// Anything else, in words for the user.
    #[error("{0}")]
    Failed(String),
}

impl From<String> for SignInError {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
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
    /// Its directory in the shared folder: there is one login for the
    /// services of all projects.
    dir: PathBuf,
    /// Where this service runs the steps.
    zones: PathBuf,
    own_program: PathBuf,
    /// The daemon that waits for a step before it ends.
    life: Option<Lifetime>,
}

/// One change of a login: nobody else touches it, and the daemon doesn't end.
#[derive(Debug)]
pub(crate) struct Changing {
    _one: FileLock,
    _busy: Option<Busy>,
}

/// Renews a login until it is dropped.
#[derive(Debug)]
pub(crate) struct Renewal(#[expect(dead_code, reason = "dropping it ends the thread")] Sender<()>);

impl SignIn {
    /// The one of `agent`, a name of the config, if its driver has one and
    /// the user placed no login by hand.
    #[must_use]
    pub fn new(
        shared: &SharedDir,
        data_dir: &Path,
        agent: &str,
        config: &BackendConfig,
        own_program: &Path,
    ) -> Option<Self> {
        Some(Self {
            agent: agent.to_owned(),
            config: config.clone(),
            place: config.sign_in.clone()?,
            dir: shared.path().join(SIGN_IN_DIR).join(dir_name(agent)),
            zones: data_dir.join(SIGN_IN_DIR).join(dir_name(agent)),
            own_program: own_program.to_path_buf(),
            life: None,
        })
    }

    /// The daemon of `life` ends only after a step that runs. A provider may
    /// take the old login back once it gave a new one, so the new one must
    /// reach the disk.
    #[must_use]
    pub(crate) fn kept_alive_by(mut self, life: &Lifetime) -> Self {
        self.life = Some(life.clone());
        self
    }

    /// Who is signed in. The program renews a login that is about to end.
    ///
    /// # Errors
    /// The driver can't run, or fails.
    pub fn account(&self) -> Result<Option<Account>, SignInError> {
        self.step(STATUS)
    }

    pub(crate) fn agent(&self) -> &str {
        &self.agent
    }

    /// Whether the driver can sign in with a code that the user pastes.
    pub(crate) fn takes_pasted_code(&self) -> bool {
        self.place.paste_code
    }

    /// The directory where the program keeps the login.
    #[must_use]
    pub fn kept(&self) -> PathBuf {
        self.dir.join(KEPT_DIR)
    }

    /// The file with the login, in that directory.
    pub(crate) fn login_file(&self) -> &str {
        &self.place.file
    }

    /// Signs out.
    ///
    /// # Errors
    /// The driver can't run or fails, someone is still signed in, or somebody
    /// signs in just now: that login would come after this.
    pub fn end(&self) -> Result<(), SignInError> {
        let _only = self.only_window()?;
        clear_new(&self.dir).map_err(|err| self.problem(&err.to_string()))?;
        match self.step(END)? {
            None => Ok(()),
            Some(_) => Err(format!("agent `{}` is still signed in", self.agent).into()),
        }
    }

    fn step(&self, step: &str) -> Result<Option<Account>, SignInError> {
        let _changing = self.change()?;
        let ended = self.run(step).map_err(|err| self.problem(&err.to_string()));
        // A renewal may need a site that only the sign-in uses.
        let answer = self.answer(ended?).map_err(|why| match self.check_sites() {
            Ok(()) => why,
            Err(missing) => format!("{why}\n{missing}"),
        });
        Ok(answer?)
    }

    /// Two programs must not renew the same login at once: the second would use
    /// what the first already spent. Also when they run for other projects.
    pub(crate) fn change(&self) -> Result<Changing, SignInError> {
        let changing = self.only_step()?;
        self.settle_new(&changing)?;
        Ok(changing)
    }

    /// Puts a new login that waits in the place of the old one. No renewal of
    /// the old one runs meanwhile, so none can bring it back.
    pub(crate) fn settle_new(&self, _: &Changing) -> Result<(), String> {
        settle(&self.dir, &self.kept(), &self.place.file)
            .map_err(|err| self.problem(&format!("the new login can't be moved: {err}")))
    }

    /// Like [`Self::change`], but leaves a new login where it waits.
    pub(crate) fn only_step(&self) -> Result<Changing, SignInError> {
        let dir = self.make_dirs().and_then(|()| File::open(&self.dir));
        let dir = dir.map_err(|err| self.problem(&err.to_string()))?;
        let one = FileLock::wait(dir, LONGEST_WAIT).map_err(|err| match err {
            FileLockError::Taken => self.problem("another window of Ruvi is busy with it"),
            FileLockError::Io(err) => self.problem(&err.to_string()),
        })?;
        // Only now: the daemon need not wait for somebody else's step.
        let enter = |life: &Lifetime| life.enter(Kind::Login).ok_or(SignInError::Leaves);
        Ok(Changing {
            _one: one,
            _busy: self.life.as_ref().map(enter).transpose()?,
        })
    }

    pub(crate) fn make_dirs(&self) -> io::Result<()> {
        // Each on its own, so that none of them is a link.
        self.dir.parent().map_or(Ok(()), ensure_private_dir)?;
        ensure_private_dir(&self.dir)?;
        ensure_private_dir(&self.kept())
    }

    /// Fails with what to write in the config when a site of the sign-in is
    /// missing there.
    pub(crate) fn check_sites(&self) -> Result<(), String> {
        self.config.check_sign_in_sites(&self.agent)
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
        let (command, _guard) = self.command(step, &zone, (&self.kept(), None))?;
        Ok(follow(
            command,
            STEP_TIMEOUT,
            &RunStop::default(),
            None,
            &mut |_| {},
        )?)
    }

    /// An empty zone named `name`, which reaches the agent's sites.
    pub(crate) fn zone(&self, name: &str) -> Result<BareZone, LaunchError> {
        self.make_dirs()?;
        ensure_private_dir(&self.zones)?;
        let hosts = self.config.parsed_sites(&self.agent);
        let hosts = hosts.map_err(|err| LaunchError::SignIn(err.to_string().into()))?;
        BareZone::new(&self.zones.join(name), EgressPolicy::new(hosts))
    }

    /// The driver's `step` in `zone`. It can write only `login`, which it sees
    /// as the login's directory, and its temporary one. `callback` is where the
    /// zone leaves the socket that reaches its ports.
    pub(crate) fn command(
        &self,
        step: &str,
        zone: &BareZone,
        (login, callback): (&Path, Option<&Path>),
    ) -> Result<(Sandbox, StubGuard), LaunchError> {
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
            writable_dirs: &[(login, &kept)],
            shimmed_programs: &[],
            hidden_dirs: &[],
            canary_env_file: None,
        };
        let sandboxes = Sandboxes::new(self.own_program.clone());
        let (program, mut args) = program_of(&self.config)?;
        args.extend([SIGN_IN_COMMAND, step].map(OsString::from));
        Ok(sandboxes.zone_a(&spec, program.as_os_str(), &args)?)
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where this service runs the steps.
    pub(crate) fn zones(&self) -> &Path {
        &self.zones
    }

    /// Gives an agent the login, read-only, and renews it while the agent
    /// runs. `home` is the agent's, still to be mounted.
    pub(crate) fn lend(&self, home: &Path, mounts: &mut AgentHome) -> Result<Renewal, LaunchError> {
        let account = self.account()?;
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

#[cfg(all(test, target_os = "linux"))]
#[path = "sign_in_race_tests.rs"]
mod race_tests;

#[cfg(test)]
mod tests {
    use std::path::Component;

    use super::*;

    #[test]
    fn an_account_is_read_whatever_its_date_looks_like() {
        for (date, ends_at) in [(r#""2027-01-01""#, Some("2027-01-01")), ("17", None)] {
            let line = format!(r#"{{"account":{{"name":"me","endsAt":{date}}}}}"#);
            let account = serde_json::from_str::<Answer>(&line).unwrap().account;
            assert_eq!(account.unwrap().ends_at.as_deref(), ends_at);
        }
    }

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
