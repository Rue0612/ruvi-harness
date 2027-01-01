//! Plugin mode: Ruvi starts `ruvi-harness` and talks to it over
//! stdin/stdout. `:harness` forwards requests over `daemon.sock` to
//! `ruvi-harnessd` off the message loop, returning results via `ui/notify`
//! (`ui/tab/open`).

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ruvi_plugin_sdk::protocol::{
    Capability, CommandCompleteParams, CommandRunParams, INVALID_PARAMS, Level, METHOD_NOT_FOUND,
    MessageParams, PROTOCOL_VERSION, TabOpenParams, methods,
};
use ruvi_plugin_sdk::tokio::framing::{read_message, write_message};
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde_json::{Value, json};
use tokio::io::BufReader;
use tokio::sync::mpsc;

#[cfg(unix)]
use crate::agents_map::AgentsMap;
#[cfg(unix)]
use crate::areas_screen::AreasScreen;
#[cfg(unix)]
use crate::chat::Chats;
#[cfg(unix)]
use crate::chats_view::ChatsView;
#[cfg(unix)]
use crate::code_map_screen::CodeMapScreen;
use crate::commands::{
    self, CHAT_COMMAND_NAME, CODE_MAP_COMMAND_NAME, COMMAND_NAME, ConfirmAsk, NEW_COMMAND_NAME,
    Outcome, PROJECT_COMMAND_NAME, STATS_COMMAND_NAME, Subcommand, WORKTREES_COMMAND_NAME,
};
use crate::complete;
pub(crate) use crate::confirm::ask_user;
use crate::help::HelpAccess;
#[cfg(unix)]
use crate::home::{About, Home};
#[cfg(unix)]
use crate::plan_text::{PlanTexts, WRITTEN};
use crate::prompt_context::PromptContext;
#[cfg(unix)]
use crate::team_waits::TeamWaits;
#[cfg(unix)]
use crate::worktrees_view::WorktreesView;
#[cfg(unix)]
use tabs::Windows;
#[cfg(unix)]
pub(crate) use tabs::{go_to_asking, open_asleep, open_chat};

#[path = "plugin_start.rs"]
mod start;
use start::Session;
#[cfg(unix)]
use start::USER_ACTS;

/// Minimal grants this thin UI plugin needs inside Ruvi's sandbox (ADR 0015),
/// as named in the plugin's `allow` list.
pub(crate) const REQUIRED_GRANTS: &[Capability] = &[
    Capability::Ui,
    Capability::Review,
    Capability::EditorRead,
    Capability::ProjectRead,
    // For the other open Ruvis (`other_ruvis.rs`).
    Capability::ListenLocal,
];

#[cfg(unix)]
#[path = "plugin_commands.rs"]
mod commands_window;
#[cfg(unix)]
#[path = "plugin_project.rs"]
mod project;
#[cfg(unix)]
#[path = "plugin_restart.rs"]
mod restart;
#[cfg(unix)]
#[path = "plugin_tabs.rs"]
mod tabs;
#[cfg(unix)]
#[path = "plugin_team.rs"]
mod team;
#[cfg(unix)]
#[path = "plugin_waits.rs"]
mod waits;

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
    #[cfg(unix)]
    plugin.chats.finish().await;
    #[cfg(unix)]
    if let Some(session) = &plugin.session {
        session.others.close();
        plugin.texts.finish(session.config.saved_chats_days);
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

struct Plugin {
    host: Host,
    session: Option<Session>,
    granted: Vec<Capability>,
    help: HelpAccess,
    /// Problems found in `initialize`, not yet shown (see `plugin_start.rs`).
    problems: Vec<String>,
    /// Ruvi said `initialized`: it may be called.
    ready: bool,
    /// One git-changing `:harness` at a time: two git commands on one
    /// repository can race. Prompts, cancel and stop do not take it.
    busy: Arc<AtomicBool>,
    /// The open chat tabs.
    #[cfg(unix)]
    chats: Chats,
    #[cfg(unix)]
    home: Home,
    #[cfg(unix)]
    map: AgentsMap,
    #[cfg(unix)]
    waits: TeamWaits,
    #[cfg(unix)]
    teams: AreasScreen,
    #[cfg(unix)]
    code_map: CodeMapScreen,
    #[cfg(unix)]
    worktrees: WorktreesView,
    #[cfg(unix)]
    saved: ChatsView,
    #[cfg(unix)]
    windows: Windows,
    /// The plans the user edits as text.
    #[cfg(unix)]
    texts: PlanTexts,
}

impl Plugin {
    fn new(host: Host) -> Self {
        #[cfg(unix)]
        let (home, windows) = (Home::default(), Windows::default());
        let help = HelpAccess::default();
        Self {
            #[cfg(unix)]
            chats: Chats::new(host.clone(), &home.sign_ins, &windows.models, &help),
            help,
            host,
            session: None,
            granted: Vec::new(),
            problems: Vec::new(),
            ready: false,
            busy: Arc::new(AtomicBool::new(false)),
            #[cfg(unix)]
            home,
            #[cfg(unix)]
            map: AgentsMap::default(),
            #[cfg(unix)]
            waits: TeamWaits::default(),
            #[cfg(unix)]
            teams: AreasScreen::default(),
            #[cfg(unix)]
            code_map: CodeMapScreen::default(),
            #[cfg(unix)]
            worktrees: WorktreesView::default(),
            #[cfg(unix)]
            saved: ChatsView::default(),
            #[cfg(unix)]
            windows,
            #[cfg(unix)]
            texts: PlanTexts::default(),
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
                Ok(json!({ "protocolVersion": PROTOCOL_VERSION, "subscribe": [WRITTEN] }))
            }
            methods::SHUTDOWN => Ok(Value::Null),
            methods::COMMAND_RUN => {
                #[cfg(unix)]
                {
                    self.new_action();
                    self.check_daemon();
                }
                let run: CommandRunParams = serde_json::from_value(params).map_err(invalid)?;
                self.tell_problems();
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
        #[cfg(unix)]
        if USER_ACTS.contains(&method) {
            self.new_action();
            self.check_daemon();
        }
        match method {
            #[cfg(unix)]
            methods::UI_INPUT_SUBMIT => self.submit(params),
            #[cfg(unix)]
            methods::UI_INPUT_CLOSED => self.input_closed(params),
            #[cfg(unix)]
            methods::UI_INPUT_KEY => self.input_key(params),
            #[cfg(unix)]
            methods::HOME_SHOW => {
                self.tell_problems();
                self.open_home(About::Agent, true);
            }
            #[cfg(unix)]
            methods::HOME_ACTION => self.home_action(params),
            #[cfg(unix)]
            methods::EDITOR_EVENT => self.texts.saved(&self.host, &params),
            #[cfg(unix)]
            methods::UI_KEY => self.view_key(params),
            #[cfg(unix)]
            methods::UI_FIELD_SUBMIT => self.field_submit(&params),
            #[cfg(unix)]
            methods::UI_CLOSED => self.view_closed(&params),
            #[cfg(unix)]
            methods::UI_RESIZED => self.view_resized(&params),
            #[cfg(unix)]
            methods::CHAT_OPEN => self.chat_open(params),
            #[cfg(unix)]
            methods::CHAT_MAP => self.chat_map(params),
            #[cfg(unix)]
            methods::UI_PENDING_OPEN => self.pending_open(params),
            #[cfg(unix)]
            methods::REVIEW_RESOLVED => self.review_resolved(params),
            #[cfg(unix)]
            methods::REVIEW_PULL_REQUEST => self.chats.pull_opened(&params),
            #[cfg(unix)]
            methods::REVIEW_UNDONE => self.chats.review_undone(&self.host, &params),
            #[cfg(unix)]
            methods::UI_FLOW_ACTION => self.flow_action(&params),
            #[cfg(unix)]
            methods::UI_FLOW_CLOSED => self.flow_closed(&params),
            methods::INITIALIZED => self.initialized(),
            methods::EXIT => return Flow::Exit,
            _ => {}
        }
        Flow::Continue
    }

    /// Runs a command of the plugin.
    fn command(&self, run: &CommandRunParams) {
        #[cfg(unix)]
        match run.name.as_str() {
            WORKTREES_COMMAND_NAME => return self.list_worktrees(),
            NEW_COMMAND_NAME => return self.open_home(About::Agent, false),
            PROJECT_COMMAND_NAME => return self.open_project_map(),
            CODE_MAP_COMMAND_NAME => return self.open_code_map(),
            CHAT_COMMAND_NAME => return self.list_chats(),
            STATS_COMMAND_NAME => return self.show_stats(),
            _ => {}
        }
        if run.name != COMMAND_NAME {
            self.tell_user(Level::Error, &format!("unknown command :{}", run.name));
            return;
        }
        match commands::parse(&run.args) {
            Ok(sub) => self.run_command(sub),
            Err(err) => self.tell_user(Level::Error, &err),
        }
    }

    /// Runs `:harness` off the message loop. Ruvi gets its answer at once; the
    /// result comes as a message.
    fn run_command(&self, sub: Subcommand) {
        #[cfg(unix)]
        match sub {
            Subcommand::Home => return self.open_project(),
            Subcommand::Project => return self.open_project_map(),
            Subcommand::CodeMap => return self.open_code_map(),
            Subcommand::Teams => return self.open_teams(false),
            Subcommand::Chat => return self.list_chats(),
            Subcommand::SignIn(agent) => return self.show_sign_ins(agent),
            Subcommand::Notifications => return self.show_notices(),
            Subcommand::Notes => return self.show_notes(),
            Subcommand::Stats => return self.show_stats(),
            Subcommand::Commands => return self.show_commands(),
            Subcommand::Restart => return self.restart(),
            _ => {}
        }
        let Some((root, session)) = self.project() else {
            return;
        };
        let socket_path = session.socket();
        let uses_git = sub.uses_git();
        if uses_git && self.busy.swap(true, Ordering::AcqRel) {
            return self.tell_user(Level::Warn, "still busy");
        }
        let (plugin_host, busy, ui) = (self.host.clone(), self.busy.clone(), self.has_ui());
        let (asker, runtime) = (self.host.clone(), tokio::runtime::Handle::current());
        let help = self.help.clone();
        tokio::spawn(async move {
            let context = match sub {
                Subcommand::Prompt(..) => PromptContext::fetch(&plugin_host, &help).await,
                _ => PromptContext::default(),
            };
            let outcome = tokio::task::spawn_blocking(move || {
                let mut ask =
                    |params: &Value| ask_user(&runtime, &asker, params, None).is_allowed();
                // Without the ui grant there is no dialog, so tools are denied.
                let confirm: Option<&mut ConfirmAsk<'_>> = ui.then_some(&mut ask);
                commands::run_via_daemon(&sub, &root, &socket_path, confirm, context)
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
            self.tell_user(Level::Warn, "no project is open");
        }
        open
    }

    /// Whether `what` may use Ruvi's screen; says so when it may not.
    fn needs_ui(&self, what: &str) -> bool {
        if !self.has_ui() {
            self.tell_user(
                Level::Warn,
                &format!(":harness {what} needs the {} grant", Capability::Ui.name()),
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
                (Some(source), Some(session)) => {
                    let found = tokio::task::spawn_blocking(move || session.complete(source));
                    found.await.unwrap_or_default()
                }
                _ => Vec::new(),
            };
            host.respond(&id, Ok(json!({ "items": items })));
        });
    }

    fn has_ui(&self) -> bool {
        self.granted.contains(&Capability::Ui)
    }

    /// Shows `message` in Ruvi, or logs it when the plugin may not.
    fn tell_user(&self, level: Level, message: &str) {
        let (host, ui, message) = (self.host.clone(), self.has_ui(), message.to_owned());
        tokio::spawn(async move { show(&host, ui, level, message).await });
    }
}

/// Opens the tab an outcome asks for, then shows its message.
async fn report(host: &Host, ui: bool, outcome: Outcome) {
    let (mut message, mut level) = (outcome.message, outcome.level);
    if let Some((root, title)) = outcome.open_tab.filter(|_| ui) {
        let params = TabOpenParams {
            root: root.to_string_lossy().into_owned(),
            title: Some(title),
            focus: true,
            transcript: false,
            chat: false,
            home: false,
            at_start: false,
        };
        if let Err(err) = host.request::<_, Value>(methods::TAB_OPEN, &params).await {
            message = format!("cannot open a tab: {}", err.message);
            level = Level::Error;
        }
    }
    show(host, ui, level, message).await;
}

pub(crate) async fn show(host: &Host, ui: bool, level: Level, message: String) {
    let params = MessageParams { message, level };
    if !ui {
        return host.notify(methods::LOG, &params);
    }
    if let Err(err) = host.request::<_, Value>(methods::UI_NOTIFY, &params).await {
        eprintln!("ruvi-harness: cannot show a message: {err}");
    }
}

#[cfg(test)]
#[path = "plugin_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "plugin_elsewhere_tests.rs"]
mod elsewhere_tests;
