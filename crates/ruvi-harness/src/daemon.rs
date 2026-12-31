//! The plugin's one way to `ruvi-harnessd`. Ruvi starts the daemon
//! (`service/start`): on the first use, and when a call finds it gone.
//!
//! A failed start holds until the user does something again, so the many
//! calls of one action never try twice.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ruvi_harnessd::client::{self, ClientError};
use ruvi_plugin_sdk::protocol::Level;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

#[path = "daemon_start.rs"]
mod start;

use start::Starter;

/// The code of the error of a call that found no daemon and could not start
/// one. The daemon never sends it.
const NOT_STARTED: i64 = -32099;
/// What the user reads while the daemon can't be replaced yet.
const WAITS: &str =
    "the harness restarts once its work ends. :Harness restart stops the agents and does it now";
/// The daemon's code for a call it did not take because it restarts.
const RESTARTING: i64 = -32009;
/// The calls that put an agent to work.
const WORK: &[&str] = &[
    "agent/prompt",
    "agent/start",
    "chat/continue",
    "code/organize",
    "review/explain",
    "review/search",
    "review/words",
    "team/answer",
];
const NO_CODE_MAP: &str = "Agents have no code map: run `ruvi --sync`";

/// Where the daemon answers, and how it is started.
#[derive(Clone)]
pub struct Daemon {
    /// `None` when Ruvi doesn't run the harness's service: nobody answers.
    socket: Option<PathBuf>,
    /// `None` without Ruvi, as in tests: nothing is started then.
    starter: Option<Arc<Starter>>,
}

impl Daemon {
    /// The daemon on the `socket` that Ruvi names, which starts it when a
    /// call needs it.
    #[must_use]
    pub fn started_by(host: Host, socket: Option<PathBuf>) -> Self {
        let starter = Arc::new(Starter::new(host, socket.clone()));
        Self {
            socket,
            starter: Some(starter),
        }
    }

    /// The same daemon, for what runs by itself: it is never started.
    #[must_use]
    pub fn passive(&self) -> Self {
        Self {
            socket: self.socket.clone(),
            starter: None,
        }
    }

    /// Ruvi started: says so to a daemon that already runs, without
    /// starting one.
    pub fn attach(&self) {
        if let Some(starter) = &self.starter {
            starter.attach();
        }
    }

    #[must_use]
    pub fn socket(&self) -> Option<&Path> {
        self.socket.as_deref()
    }

    /// The user did something: a start that failed may be tried again.
    pub fn new_action(&self) {
        if let Some(starter) = &self.starter {
            starter.new_action();
        }
    }

    /// Grows each time the daemon goes away: the agents a chat knew went
    /// with it.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.starter.as_ref().map_or(0, |s| s.generation())
    }

    /// Why no daemon can be had for a message, if none can. Starts it when
    /// none listens.
    pub async fn unavailable(&self) -> Option<String> {
        self.starter.as_ref()?;
        let client = DaemonClient::new(self);
        let asked = tokio::task::spawn_blocking(move || client.call("daemon/status", &Value::Null));
        let err = asked.await.ok()?.err()?;
        let not_started =
            matches!(&err, ClientError::DaemonError { code, .. } if *code == NOT_STARTED);
        not_started.then(|| err.to_string())
    }

    /// Asks the daemon whether it should be replaced or misses something,
    /// and says so. A daemon with an update or a changed config is asked to
    /// retire: it ends once its agents are done, and the next one starts.
    /// Blocks on the daemon.
    pub fn check(&self) {
        let (Some(starter), Some(socket)) = (&self.starter, self.socket()) else {
            return;
        };
        let client = client::DaemonClient::new(socket);
        let Ok(status) = client.call("daemon/status", &Value::Null) else {
            return;
        };
        // Asked each time, as an update can be installed at any moment. It
        // runs, so Ruvi asks the user nothing. A refusal is told by Ruvi, and
        // the daemon's own report below still counts.
        let _ = starter.start();
        if let Some(problem) = status["configError"].as_str() {
            starter.tell(Level::Error, &format!("config.toml: {problem}"));
        }
        if status["indexer"] == false {
            starter.tell(Level::Warn, NO_CODE_MAP);
        }
        let changed = status["configChanged"] == true;
        let update = starter.update_pending();
        if !(update || changed) || status["retiring"] == true {
            return;
        }
        // Held until the daemon can be told that this Ruvi waits for it.
        starter.attach();
        let Ok(retiring) = client.call("daemon/retire", &json!({ "now": false })) else {
            return;
        };
        // Ruvi says "update" for both.
        let what = if changed {
            "config.toml changed"
        } else {
            "Update ready"
        };
        if matches!(retiring["waitingFor"].as_u64(), Some(1..)) {
            starter.tell(Level::Info, &format!("{what}: {WAITS}"));
        }
    }
}

impl std::fmt::Debug for Daemon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Daemon").field(&self.socket).finish()
    }
}

impl PartialEq for Daemon {
    fn eq(&self, other: &Self) -> bool {
        self.socket == other.socket
    }
}

impl Eq for Daemon {}

impl From<PathBuf> for Daemon {
    fn from(socket: PathBuf) -> Self {
        Self {
            socket: Some(socket),
            starter: None,
        }
    }
}

impl From<&PathBuf> for Daemon {
    fn from(socket: &PathBuf) -> Self {
        socket.clone().into()
    }
}

impl From<&Path> for Daemon {
    fn from(socket: &Path) -> Self {
        socket.to_path_buf().into()
    }
}

impl From<&Daemon> for Daemon {
    fn from(daemon: &Daemon) -> Self {
        daemon.clone()
    }
}

type Answerer<'a> = dyn FnMut(&str, &Value) -> Result<Value, (i64, String)> + 'a;

/// [`client::DaemonClient`], which starts the daemon when a call needs it.
/// Its calls block, so they stay off the message loop.
pub struct DaemonClient {
    daemon: Daemon,
    quiet: bool,
}

impl DaemonClient {
    #[must_use]
    pub fn new(daemon: impl Into<Daemon>) -> Self {
        Self {
            daemon: daemon.into(),
            quiet: false,
        }
    }

    /// Never starts the daemon: for what runs by itself, not asked by the
    /// user.
    #[must_use]
    pub const fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }

    pub fn call(&self, method: &str, params: &Value) -> Result<Value, ClientError> {
        self.made(method, |client| client.call(method, params))
    }

    pub fn call_answering(
        &self,
        method: &str,
        params: &Value,
        answer: &mut Answerer<'_>,
    ) -> Result<Value, ClientError> {
        self.made(method, |client| {
            client.call_answering(method, params, answer)
        })
    }

    pub fn call_streaming(
        &self,
        method: &str,
        params: &Value,
        answer: &mut Answerer<'_>,
        notified: &mut dyn FnMut(&str, &Value),
    ) -> Result<Value, ClientError> {
        self.made(method, |client| {
            client.call_streaming(method, params, answer, notified)
        })
    }

    /// Why nobody answers when Ruvi named no socket. Asking for the start
    /// makes Ruvi tell the user what is missing.
    fn nobody(&self) -> String {
        let starter = self.daemon.starter.as_ref().filter(|_| !self.quiet);
        let refused = starter.and_then(|starter| starter.start().err());
        refused.unwrap_or_else(|| start::NOT_STARTED_HERE.to_owned())
    }

    /// Makes the call, starting the daemon when none listens and waiting when
    /// it restarts: in both cases nothing of the call was done.
    fn made(
        &self,
        method: &str,
        mut call: impl FnMut(&client::DaemonClient) -> Result<Value, ClientError>,
    ) -> Result<Value, ClientError> {
        let Some(socket) = self.daemon.socket() else {
            return Err(not_started(self.nobody()));
        };
        let client = client::DaemonClient::new(socket);
        let Some(starter) = &self.daemon.starter else {
            return call(&client);
        };
        if !self.quiet && !starter.answered() {
            // A daemon that runs anyway answers below.
            let _ = starter.start();
        }
        if !self.quiet && WORK.contains(&method) {
            self.daemon.check();
        }
        loop {
            let before = starter.generation();
            match call(&client) {
                Err(ClientError::NotRunning(_)) if !self.quiet => {
                    starter.start().map_err(not_started)?;
                    return call(&client);
                }
                Err(ClientError::DaemonError {
                    code: RESTARTING, ..
                }) => starter.wait_restart(before).map_err(not_started)?,
                answered => return answered,
            }
        }
    }
}

const fn not_started(message: String) -> ClientError {
    ClientError::DaemonError {
        code: NOT_STARTED,
        message,
    }
}

#[cfg(test)]
#[path = "daemon_tests.rs"]
mod tests;
