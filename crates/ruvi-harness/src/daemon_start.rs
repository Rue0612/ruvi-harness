//! Asks Ruvi to start the daemon (`service/start`), and stays attached to it
//! (`daemon/attach`), which tells the daemon that a Ruvi is open and tells
//! the plugin when the daemon is gone.

use std::collections::HashSet;
use std::io::{BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use ruvi_harness_sandbox::bounded_line::{BoundedLine, read_bounded_line};
use ruvi_harness_sandbox::unix_socket;
use ruvi_plugin_sdk::protocol::{
    Level, METHOD_NOT_FOUND, MessageParams, ServiceStartResult, ServiceState, methods,
};
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde_json::{Value, json};
use tokio::runtime::Handle;

use super::RESTARTING;

const ATTACH: &str = "daemon/attach";
/// Most bytes of a line on the attached connection, which carries little.
const ATTACH_LINE_BYTES: usize = 4096;
const DECLINED: &str = "the harness's service was not started, because you said no. \
                        Try again to be asked again";
/// Ruvi itself shows the reason, with the log's path.
const NOT_STARTED_HERE: &str = "the harness's service did not start";
const OLD_RUVI: &str = "this Ruvi can't start the harness's service: update it";

#[derive(Default)]
struct State {
    /// Set once Ruvi said that the daemon runs, to whether an update of it
    /// waits.
    update_pending: Option<bool>,
    /// Why the last start failed, until the user does something again.
    failure: Option<String>,
    /// The attached connection is open.
    attached: bool,
    /// Counts the daemons that went away.
    gone: u64,
    /// Up to which of them the plugin tried to start the next one.
    replaced: u64,
    /// What was told about this daemon, to tell it once.
    told: HashSet<String>,
    /// A lost daemon was started again since the user last did something,
    /// so one that keeps crashing is not started in a loop.
    restarted: bool,
}

pub(super) struct Starter {
    host: Host,
    runtime: Handle,
    socket: PathBuf,
    state: Mutex<State>,
    /// Told when a daemon that went away was replaced, or could not be.
    back: Condvar,
    /// One `service/start` at a time; the others take its answer.
    gate: Mutex<()>,
}

impl Starter {
    pub(super) fn new(host: Host, socket: PathBuf) -> Self {
        Self {
            host,
            runtime: Handle::current(),
            socket,
            state: Mutex::default(),
            back: Condvar::new(),
            gate: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves the state usable.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn answered(&self) -> bool {
        self.state().update_pending.is_some()
    }

    pub(super) fn update_pending(&self) -> bool {
        self.state().update_pending == Some(true)
    }

    pub(super) fn generation(&self) -> u64 {
        self.state().gone
    }

    pub(super) fn new_action(&self) {
        let mut state = self.state();
        state.failure = None;
        state.restarted = false;
    }

    /// Blocks until Ruvi answers. Never call it on the message loop, which
    /// takes that answer.
    pub(super) fn start(self: &Arc<Self>) -> Result<(), String> {
        let _one = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(failure) = self.state().failure.clone() {
            return Err(failure);
        }
        let asked = self.runtime.block_on(
            self.host
                .request::<_, Value>(methods::SERVICE_START, &json!({})),
        );
        let answer = asked.map_err(|err| why(&err)).and_then(read);
        match answer {
            Ok(answer) => {
                let mut state = self.state();
                state.update_pending = Some(answer.update_pending);
                drop(state);
                self.attach();
                Ok(())
            }
            Err(failure) => {
                self.state().failure = Some(failure.clone());
                Err(failure)
            }
        }
    }

    /// Opens the attached connection, unless it is open or no daemon
    /// listens.
    pub(super) fn attach(self: &Arc<Self>) {
        let mut state = self.state();
        if state.attached {
            return;
        }
        let Ok(mut stream) = unix_socket::connect(&self.socket) else {
            return;
        };
        let request = json!({ "jsonrpc": "2.0", "id": 1, "method": ATTACH });
        if writeln!(stream, "{request}").is_err() {
            return;
        }
        state.attached = true;
        let starter = Arc::clone(self);
        std::thread::spawn(move || starter.hold(stream));
    }

    /// Waits until the attached connection is cut, then starts the daemon
    /// again, once.
    fn hold(self: Arc<Self>, stream: UnixStream) {
        let mut reader = BufReader::new(stream);
        loop {
            match read_bounded_line(&mut reader, ATTACH_LINE_BYTES) {
                // Without the method nothing cuts it. A daemon that leaves
                // refuses too, and cuts it at its end.
                Ok(BoundedLine::Line(line))
                    if refusal(&line).is_some_and(|code| code != RESTARTING) =>
                {
                    return;
                }
                Ok(BoundedLine::Line(_)) => {}
                _ => break,
            }
        }
        let again = {
            let mut state = self.state();
            state.attached = false;
            state.gone += 1;
            state.told.clear();
            !std::mem::replace(&mut state.restarted, true)
        };
        if again && let Err(why) = self.start() {
            self.tell(Level::Error, &why);
        }
        let mut state = self.state();
        state.replaced = state.gone;
        self.back.notify_all();
    }

    /// Blocks until a daemon that went away after the `before`th was
    /// replaced. A daemon that restarts answers no call until then.
    pub(super) fn wait_restart(self: &Arc<Self>, before: u64) -> Result<(), String> {
        self.attach();
        let mut state = self.state();
        while state.replaced <= before {
            if !state.attached && state.gone <= before {
                // Gone before it could be attached to.
                drop(state);
                return self.start();
            }
            state = self
                .back
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        Ok(())
    }

    /// Shows `message`, once for each daemon.
    pub(super) fn tell(&self, level: Level, message: &str) {
        if !self.state().told.insert(message.to_owned()) {
            return;
        }
        let params = MessageParams {
            message: message.to_owned(),
            level,
        };
        let _ = self.host.start_request(methods::UI_NOTIFY, &params);
    }
}

/// The code of the daemon's error, if it answered one.
fn refusal(line: &str) -> Option<i64> {
    let answer: Value = serde_json::from_str(line).ok()?;
    answer.get("error")?["code"].as_i64()
}

fn why(err: &HostError) -> String {
    if err.code == METHOD_NOT_FOUND {
        OLD_RUVI.to_owned()
    } else {
        eprintln!("ruvi-harness: the service did not start: {}", err.message);
        NOT_STARTED_HERE.to_owned()
    }
}

fn read(answer: Value) -> Result<ServiceStartResult, String> {
    let answer: ServiceStartResult = serde_json::from_value(answer)
        .map_err(|err| format!("Ruvi's answer about the service is not understood: {err}"))?;
    match answer.state {
        ServiceState::Declined => Err(DECLINED.to_owned()),
        ServiceState::Started | ServiceState::Running => Ok(answer),
    }
}
