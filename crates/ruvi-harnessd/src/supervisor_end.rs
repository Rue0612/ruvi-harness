//! The end of the daemon on [`Supervisor`] (decision `0074`): what counts as
//! at work, `daemon/retire` and `daemon/stop`, what is put away before the
//! process ends, and which teams go on in the next one.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{INVALID_PARAMS, RESTARTING, RpcError, RpcResult, Supervisor, parse_params};
use crate::cartography::find_indexer;
use crate::chats::now;
use crate::day_spend::today;
use crate::lifetime::{Attached, Busy, Kind, Leaving, Teams};
use crate::team_files::write_whole;
use crate::trusted_config::load_trusted_config;

/// Tells the next daemon that it takes the place of this one.
const RESTART_FILE: &str = "restart.json";
/// Longest between the two, in seconds. Later, the user may have left, and
/// teams cost tokens.
const RESTART_WITHIN: u64 = 5 * 60;
/// Longest a request that may write has to end.
const QUICK_WAIT: Duration = Duration::from_secs(30);
/// Longest the turns that were cut have to end.
const TURN_WAIT: Duration = Duration::from_secs(5);
/// What a request hears that comes too late.
const LEAVES: &str = "the harness's service restarts: send it again in a moment";

/// The methods with which the user asks agents for work. The first of a day
/// starts a new count of what they spend.
const ASKS_FOR_WORK: [&str; 10] = [
    "agent/prompt",
    "plan/answer",
    "review/explain",
    "team/start",
    "team/approve",
    "team/go_on",
    "team/retry",
    "team/answer",
    "team/allow",
    "team/accept",
];

#[derive(Deserialize)]
struct RetireParams {
    /// Cuts what still runs.
    #[serde(default)]
    now: bool,
}

#[derive(Serialize, Deserialize)]
struct Restart {
    /// When, in seconds since 1970.
    at: u64,
}

/// What a request keeps running.
fn kind_of(method: &str) -> Kind {
    match method {
        "agent/start" | "agent/prompt" | "chat/continue" | "review/explain" | "review/words"
        | "team/answer" => Kind::Turn,
        "sign_in/start" => Kind::SignIn,
        "review/proofs" | "review/mutants" => Kind::Proof,
        "agent/list" => Kind::Watch,
        _ if method.starts_with("daemon/") => Kind::Watch,
        _ => Kind::Quick,
    }
}

impl Teams for Supervisor {
    fn can_go_on(&self) -> bool {
        self.goals.can_go_on(self.has_free_place())
    }

    fn only_here(&self) -> usize {
        if self.config.saved_chats_days > 0 {
            return 0;
        }
        self.goals.open() + self.agents.list().len()
    }
}

impl Supervisor {
    /// Whether one more agent may run.
    pub(crate) fn has_free_place(&self) -> bool {
        let snapshot = self.quota_snapshot();
        snapshot.is_some_and(|quotas| quotas.usage.active_agents < quotas.limits.max_global_agents)
    }

    /// The request `method` runs until this is dropped.
    ///
    /// # Errors
    /// [`RESTARTING`] when it may not start any more.
    pub(crate) fn enter(&self, method: &str) -> Result<Busy, RpcError> {
        self.life.enter(kind_of(method)).ok_or_else(restarting)
    }

    /// `daemon/attach`: a Ruvi is open for as long as it keeps this.
    ///
    /// # Errors
    /// [`RESTARTING`] when the daemon leaves.
    pub(crate) fn attach(&self) -> Result<(Attached, Value), RpcError> {
        let attached = self.life.attach().ok_or_else(restarting)?;
        Ok((attached, json!({ "version": env!("CARGO_PKG_VERSION") })))
    }

    /// The user asks for something with `method`: the first one of a day
    /// starts a new count.
    pub(super) fn note_use(&self, method: &str) {
        if ASKS_FOR_WORK.contains(&method) && self.day_spend.starts(&today()) {
            if let Ok(mut state) = self.lock_state() {
                state.quotas.set_usage(0, 0);
            }
            self.keep_day_spend();
        }
    }

    /// Writes down what was spent, so the next daemon counts on.
    pub(crate) fn keep_day_spend(&self) {
        self.day_spend.keep(|| {
            let usage = self.quota_snapshot()?.usage;
            Some((usage.tokens_used, usage.cost_micros_used))
        });
    }

    pub(super) fn handle_retire(&self, params: Value) -> RpcResult {
        let req: RetireParams = parse_params(params)?;
        if !self.life.retire(req.now) {
            let why = "no open Ruvi could start the next service";
            return Err((INVALID_PARAMS, why.to_owned()));
        }
        let waiting = self.life.waiting_for(self);
        Ok(json!({ "waitingFor": waiting.unwrap_or_default() }))
    }

    /// Whether it was decided to leave.
    pub(crate) fn leaves(&self) -> bool {
        self.life.leaves()
    }

    /// Leaves at once.
    pub(crate) fn stop(&self) {
        self.life.stop();
    }

    pub(super) fn handle_stop(&self) -> Value {
        self.stop();
        json!({})
    }

    /// Adds to `daemon/status` whether another daemon should take its place,
    /// and what it waits for.
    pub(super) fn add_life(&self, status: &mut Value) {
        let waiting = self.life.waiting_for(self);
        let on_disk = self.config_file.as_deref().map(load_trusted_config);
        let (changed, error) = match on_disk {
            Some(Ok(config)) => (config != self.config, None),
            Some(Err(err)) => (false, Some(err.to_string())),
            None => (false, None),
        };
        let indexer = self.trampoline.as_deref().and_then(find_indexer);
        status["retiring"] = json!(waiting.is_some());
        status["waitingFor"] = json!(waiting);
        status["configChanged"] = json!(changed);
        status["configError"] = json!(error);
        status["indexer"] = json!(indexer.is_some());
    }

    /// Waits until the daemon has to leave.
    #[must_use]
    pub fn wait_for_end(&self, ends_unused: bool, grace: Duration) -> Leaving {
        self.life.wait_for_end(self, ends_unused, grace)
    }

    /// Puts everything away. Nothing new starts any more, and the process has
    /// to end after this.
    pub fn leave(&self, why: Leaving) {
        // Who waits for news hears it and goes.
        self.agents.changes().tell();
        self.life.drain(&[Kind::Quick, Kind::Watch], QUICK_WAIT);
        // From here on nothing of what is cut counts as an agent's failure.
        self.goals.freeze();
        self.signing_in.cancel();
        self.close_all_agents();
        self.life.drain(&[Kind::Turn, Kind::SignIn], TURN_WAIT);
        // One that was just opening.
        self.close_all_agents();
        if why == Leaving::Retired {
            self.write_restart();
        }
        self.keep_day_spend();
    }

    fn close_all_agents(&self) {
        thread::scope(|scope| {
            for agent in self.agents.list() {
                let info = agent.info;
                scope.spawn(move || self.close_agent(&info.repo_root, &info.id));
            }
        });
    }

    fn restart_file(&self) -> PathBuf {
        self.collective.data_dir().join(RESTART_FILE)
    }

    fn write_restart(&self) {
        let bytes = serde_json::to_vec(&Restart { at: now() }).map_err(io::Error::from);
        let dir = self.collective.data_dir();
        if let Err(err) = bytes.and_then(|bytes| write_whole(dir, RESTART_FILE, &bytes)) {
            eprintln!("ruvi-harnessd: teams will wait for you after the restart: {err}");
        }
    }

    /// Whether this daemon takes the place of one that retired just now.
    /// Counts once.
    pub(crate) fn take_restart(&self) -> bool {
        let file = self.restart_file();
        let Ok(bytes) = fs::read(&file) else {
            return false;
        };
        // One that stays would count again after a crash.
        if let Err(err) = fs::remove_file(&file) {
            eprintln!("ruvi-harnessd: teams wait for you: {err}");
            return false;
        }
        let restart = serde_json::from_slice::<Restart>(&bytes).ok();
        let age = restart.and_then(|restart| now().checked_sub(restart.at));
        age.is_some_and(|age| age <= RESTART_WITHIN)
    }
}

/// The answer to what comes while the daemon makes place for the next one.
pub(crate) fn restarting() -> RpcError {
    (RESTARTING, LEAVES.to_owned())
}

#[cfg(test)]
#[path = "supervisor_end_tests.rs"]
mod tests;
