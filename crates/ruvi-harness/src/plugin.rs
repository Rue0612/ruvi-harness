//! Plugin mode: Ruvi starts `ruvi-harness` and talks to it over
//! stdin/stdout. `:Harness` forwards requests over `daemon.sock` to
//! `ruvi-harnessd` off the message loop, returning results via `ui/notify`
//! (`ui/tab/open`).

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ruvi_harnessd::config::HarnessConfig;
use ruvi_plugin_sdk::tokio::framing::{read_message, write_message};
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde_json::{Value, json};
use tokio::io::BufReader;
use tokio::sync::mpsc;

#[cfg(unix)]
use crate::chat::Chats;
use crate::commands::{
    self, COMMAND_NAME, ConfirmAsk, Outcome, Subcommand, WORKTREES_COMMAND_NAME,
};
use crate::complete;
use crate::confirm;
use crate::diagnostics;
#[cfg(unix)]
use crate::home::{Home, Place};
use crate::protocol::{
    CommandCompleteParams, CommandRunParams, ConfirmResult, INVALID_PARAMS, InitializeParams,
    Level, METHOD_NOT_FOUND, NotifyParams, PROTOCOL_VERSION, REQUIRED_GRANTS, TabOpenParams,
    methods,
};
#[cfg(unix)]
use crate::protocol_home::methods as home_methods;
#[cfg(unix)]
use crate::worktrees_view::WorktreesView;

#[cfg(unix)]
#[path = "plugin_tabs.rs"]
mod tabs;

/// The grant `ui/notify` and `tab/open` need; without it, messages go to
/// Ruvi's log.
const UI_GRANT: &str = "ui";

/// Runs the plugin until Ruvi sends `exit` or closes stdin.
pub async fn run() -> io::Result<()> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        let mut out = tokio::io::stdout();
        // `Host::close` queues `null` last, so everything before it is written.
        while let Some(message) = rx.recv().await {
            if message.is_null() {
                break;
            }
            if let Err(err) = write_message(&mut out, &message).await {
                eprintln!("ruvi-harness: cannot write to Ruvi: {err}");
                break;
            }
        }
    });
    let host = Host::new(tx);
    let mut plugin = Plugin::new(host.clone());
    let mut input = BufReader::new(tokio::io::stdin());
    while let Some(message) = read_message(&mut input).await? {
        if plugin.handle(&message) == Flow::Exit {
            break;
        }
    }
    host.close();
    let _ = writer.await;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    Continue,
    Exit,
}

/// What `initialize` told the plugin.
#[derive(Clone, Debug)]
struct Session {
    root: Option<PathBuf>,
    data_dir: PathBuf,
    config: Arc<HarnessConfig>,
}

impl Session {
    fn socket(&self) -> PathBuf {
        self.data_dir
            .join(ruvi_harnessd::socket::DEFAULT_SOCKET_NAME)
    }

    #[cfg(unix)]
    fn place(&self) -> Place {
        Place {
            root: self.root.clone(),
            data_dir: self.data_dir.clone(),
            socket: self.socket(),
        }
    }
}

struct Plugin {
    host: Host,
    session: Option<Session>,
    granted: Vec<String>,
    /// Problems found in `initialize`, shown once Ruvi may be called.
    problems: Vec<String>,
    /// One git-changing `:Harness` at a time: two git commands on one
    /// repository can race. Prompts, cancel and stop do not take it.
    busy: Arc<AtomicBool>,
    /// The open chat tabs.
    #[cfg(unix)]
    chats: Chats,
    #[cfg(unix)]
    home: Home,
    #[cfg(unix)]
    worktrees: WorktreesView,
}

impl Plugin {
    fn new(host: Host) -> Self {
        Self {
            host,
            session: None,
            granted: Vec::new(),
            problems: Vec::new(),
            busy: Arc::new(AtomicBool::new(false)),
            #[cfg(unix)]
            chats: Chats::reviewing(),
            #[cfg(unix)]
            home: Home::default(),
            #[cfg(unix)]
            worktrees: WorktreesView::default(),
        }
    }

    fn handle(&mut self, message: &Value) -> Flow {
        let Some(method) = message
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            self.host.complete(message);
            return Flow::Continue;
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match message.get("id").cloned() {
            Some(id) if method == methods::COMMAND_COMPLETE => {
                self.complete(&id, params);
                Flow::Continue
            }
            Some(id) => {
                let result = self.request(&method, params);
                self.host.respond(&id, result);
                Flow::Continue
            }
            None => self.notification(&method, params),
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, HostError> {
        let invalid = |err: serde_json::Error| HostError {
            code: INVALID_PARAMS,
            message: err.to_string(),
        };
        match method {
            methods::INITIALIZE => {
                self.initialize(serde_json::from_value(params).map_err(invalid)?);
                Ok(json!({ "protocolVersion": PROTOCOL_VERSION, "subscribe": [] }))
            }
            methods::SHUTDOWN => Ok(Value::Null),
            methods::COMMAND_RUN => {
                let run: CommandRunParams = serde_json::from_value(params).map_err(invalid)?;
                self.command(&run);
                Ok(Value::Null)
            }
            _ => Err(HostError {
                code: METHOD_NOT_FOUND,
                message: format!("unknown method {method}"),
            }),
        }
    }

    fn notification(&mut self, method: &str, params: Value) -> Flow {
        match method {
            #[cfg(unix)]
            methods::UI_INPUT_SUBMIT => self.submit(params),
            #[cfg(unix)]
            methods::UI_INPUT_CLOSED => {
                self.home.closed(&params);
                self.chats.closed(params);
            }
            #[cfg(unix)]
            home_methods::UI_INPUT_KEY => {
                if !self.home.key(&params) {
                    self.chats.key(&self.host, params);
                }
            }
            #[cfg(unix)]
            home_methods::HOME_SHOW => self.open_home(true),
            #[cfg(unix)]
            home_methods::HOME_ACTION => {
                if self.home.wants_worktrees(params) {
                    self.list_worktrees();
                }
            }
            #[cfg(unix)]
            home_methods::UI_KEY => {
                if let Some(id) = self.worktrees.key(&self.host, params) {
                    self.run_command(Subcommand::Open(id));
                }
            }
            #[cfg(unix)]
            home_methods::UI_CLOSED => self.worktrees.closed(params),
            #[cfg(unix)]
            methods::CHAT_OPEN => self.chats.opened(&self.host, params),
            #[cfg(unix)]
            methods::REVIEW_RESOLVED => self.chats.review_resolved(params),
            #[cfg(unix)]
            methods::UI_FLOW_ACTION => self.chats.flow_action(&self.host, &params),
            #[cfg(unix)]
            methods::UI_FLOW_CLOSED => self.chats.flow_closed(&params),
            methods::INITIALIZED => {
                for problem in std::mem::take(&mut self.problems) {
                    self.tell_user(Level::Warn, &problem);
                }
            }
            methods::EXIT => return Flow::Exit,
            _ => {}
        }
        Flow::Continue
    }

    fn initialize(&mut self, params: InitializeParams) {
        if params.protocol_version != PROTOCOL_VERSION {
            eprintln!(
                "ruvi-harness: Ruvi speaks plugin protocol {}, this plugin {PROTOCOL_VERSION}",
                params.protocol_version
            );
        }
        let missing: Vec<&str> = REQUIRED_GRANTS
            .iter()
            .copied()
            .filter(|g| !params.granted.iter().any(|have| have == g))
            .collect();
        if !missing.is_empty() {
            self.problems.push(format!(
                "add {} to allow in its [plugin.ruvi-harness] table (:help plugin-api)",
                missing.join(", ")
            ));
        }
        let (config, problem) = HarnessConfig::from_value(&params.config);
        self.problems.extend(problem);
        self.granted = params.granted;
        self.session = Some(Session {
            root: params.root,
            data_dir: params.data_dir,
            config: Arc::new(config),
        });
    }

    /// Runs a command of the plugin.
    fn command(&self, run: &CommandRunParams) {
        #[cfg(unix)]
        if run.name == WORKTREES_COMMAND_NAME {
            return self.list_worktrees();
        }
        if run.name != COMMAND_NAME {
            self.tell_user(Level::Error, &format!("unknown command :{}", run.name));
            return;
        }
        match commands::parse(&run.args) {
            Ok(sub) => self.run_command(sub),
            Err(err) => self.tell_user(Level::Error, &format!(":{COMMAND_NAME}: {err}")),
        }
    }

    /// Runs `:Harness` off the message loop. Ruvi gets its answer at once; the
    /// result comes as a message.
    fn run_command(&self, sub: Subcommand) {
        #[cfg(unix)]
        if sub == Subcommand::Home {
            return self.open_home(false);
        }
        let Some((root, session)) = self.project() else {
            return;
        };
        let socket_path = session.socket();
        if let Subcommand::Chat(id) = sub {
            return self.chat(id, root, socket_path);
        }
        let uses_git = sub.uses_git();
        if uses_git && self.busy.swap(true, Ordering::AcqRel) {
            return self.tell_user(Level::Warn, &format!(":{COMMAND_NAME}: still busy"));
        }
        let (plugin_host, busy, ui) = (self.host.clone(), self.busy.clone(), self.has_ui());
        let (asker, runtime) = (self.host.clone(), tokio::runtime::Handle::current());
        tokio::spawn(async move {
            let diagnostics = match sub {
                Subcommand::Prompt(..) => diagnostics::fetch(&plugin_host).await,
                _ => None,
            };
            let outcome = tokio::task::spawn_blocking(move || {
                let mut ask = |params: &Value| ask_user(&runtime, &asker, params);
                // Without the ui grant there is no dialog, so tools are denied.
                let confirm: Option<&mut ConfirmAsk<'_>> = ui.then_some(&mut ask);
                commands::run_via_daemon(&sub, &root, &socket_path, confirm, diagnostics)
            })
            .await
            .unwrap_or_else(|err| Outcome {
                message: format!("failed: {err}"),
                level: Level::Error,
                open_tab: None,
            });
            if uses_git {
                busy.store(false, Ordering::Release);
            }
            report(&plugin_host, ui, outcome).await;
        });
    }

    /// The project and the session, or a message when no project is open.
    fn project(&self) -> Option<(PathBuf, Session)> {
        let open = self
            .session
            .clone()
            .and_then(|s| Some((s.root.clone()?, s)));
        if open.is_none() {
            self.tell_user(Level::Warn, &format!(":{COMMAND_NAME}: no project is open"));
        }
        open
    }

    /// Whether `what` may use Ruvi's screen; says so when it may not.
    fn needs_ui(&self, what: &str) -> bool {
        if !self.has_ui() {
            self.tell_user(
                Level::Warn,
                &format!(":{COMMAND_NAME} {what} needs the {UI_GRANT} grant"),
            );
        }
        self.has_ui()
    }

    #[cfg(not(unix))]
    fn chat(&self, _id: String, _project_root: PathBuf, _socket: PathBuf) {
        self.tell_user(
            Level::Warn,
            "ruvi-harnessd local Unix socket requires Unix (use WSL on Windows)",
        );
    }

    /// Answers `command/complete` off the message loop: the daemon call can
    /// take a moment, and Ruvi stops waiting after a second anyway. Anything
    /// that goes wrong is an empty list, since completion is only a help.
    fn complete(&self, id: &Value, params: Value) {
        let host = self.host.clone();
        let id = id.clone();
        let request: CommandCompleteParams = match serde_json::from_value(params) {
            Ok(request) => request,
            Err(err) => {
                host.respond(
                    &id,
                    Err(HostError {
                        code: INVALID_PARAMS,
                        message: err.to_string(),
                    }),
                );
                return;
            }
        };
        let source = (request.name == COMMAND_NAME)
            .then(|| complete::source(&request.args))
            .flatten();
        let session = self.session.clone();
        tokio::spawn(async move {
            let items = match (source, session) {
                (
                    Some(source),
                    Some(Session {
                        root: Some(root),
                        data_dir,
                        ..
                    }),
                ) => tokio::task::spawn_blocking(move || complete_items(source, &root, &data_dir))
                    .await
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            host.respond(&id, Ok(json!({ "items": items })));
        });
    }

    fn has_ui(&self) -> bool {
        self.granted.iter().any(|g| g == UI_GRANT)
    }

    /// Shows `message` in Ruvi, or logs it when the plugin may not.
    fn tell_user(&self, level: Level, message: &str) {
        let (host, ui, message) = (self.host.clone(), self.has_ui(), message.to_owned());
        tokio::spawn(async move { show(&host, ui, level, message).await });
    }
}

/// The values of `source` from the daemon; none when it does not answer.
#[cfg(unix)]
fn complete_items(
    source: complete::Source,
    root: &std::path::Path,
    data_dir: &std::path::Path,
) -> Vec<complete::Item> {
    let socket_path = data_dir.join(ruvi_harnessd::socket::DEFAULT_SOCKET_NAME);
    let client = ruvi_harnessd::client::DaemonClient::new(socket_path);
    complete::fetch(&client, source, root).unwrap_or_default()
}

#[cfg(not(unix))]
fn complete_items(
    _source: complete::Source,
    _root: &std::path::Path,
    _data_dir: &std::path::Path,
) -> Vec<complete::Item> {
    Vec::new()
}

/// Asks you in Ruvi's choice dialog whether an agent may run a tool. Runs on
/// a blocking thread; no answer before the daemon stops waiting is a no.
pub(crate) fn ask_user(runtime: &tokio::runtime::Handle, host: &Host, ask: &Value) -> bool {
    let Some(dialog) = confirm::dialog(ask) else {
        eprintln!("ruvi-harness: a tool's question is too long for the dialog");
        return false;
    };
    let wait = confirm::wait(ask);
    let (tx, rx) = std::sync::mpsc::channel();
    let host = host.clone();
    runtime.spawn(async move {
        let answer = host
            .request::<_, ConfirmResult>(methods::UI_CONFIRM, &dialog)
            .await;
        let _ = tx.send(answer);
    });
    match rx.recv_timeout(wait) {
        Ok(Ok(result)) => confirm::allowed(&result),
        Ok(Err(err)) => {
            eprintln!("ruvi-harness: cannot ask about a tool: {}", err.message);
            false
        }
        Err(_) => false,
    }
}

/// Opens the tab an outcome asks for, then shows its message.
async fn report(host: &Host, ui: bool, outcome: Outcome) {
    let Outcome {
        mut message,
        mut level,
        open_tab,
    } = outcome;
    if let Some((root, title)) = open_tab.filter(|_| ui) {
        let params = TabOpenParams {
            root,
            title,
            chat: false,
        };
        if let Err(err) = host.request::<_, Value>(methods::TAB_OPEN, &params).await {
            message = format!("cannot open a tab: {}", err.message);
            level = Level::Error;
        }
    }
    show(host, ui, level, message).await;
}

pub(crate) async fn show(host: &Host, ui: bool, level: Level, message: String) {
    if !ui {
        host.notify(methods::LOG, &json!({ "message": message, "level": level }));
        return;
    }
    let params = NotifyParams { message, level };
    if let Err(err) = host.request::<_, Value>(methods::UI_NOTIFY, &params).await {
        eprintln!("ruvi-harness: cannot show a message: {err}");
    }
}

#[cfg(test)]
#[path = "plugin_tests.rs"]
mod tests;
