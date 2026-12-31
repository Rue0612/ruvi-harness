//! The window of the commands that agents may run in the project (harness
//! decision `0112`), opened from the home. The daemon keeps the list, and
//! only this window and the answer to an agent's request change it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::agent_confirm::DIALOG_MESSAGE_LIMIT;
use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::config::KeysConfig;
use ruvi_harnessd::hidden_chars::show_hidden;
use ruvi_plugin_sdk::protocol::{
    ConfirmChoice, ConfirmKind, Level, Span, Style, UiConfirmParams, UiConfirmResult,
    UiFieldSubmitParams, UiKeyParams, UiResizedParams, UiUpdateParams, View, ViewField, ViewId,
    ViewKind, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::chats_view::{age, now};
use crate::daemon::Daemon;
use crate::fit;
use crate::mode::{choices, span, view_key};
use crate::models_view::ask;
use crate::singleton_float::{self, FloatState};

/// What the menu sends for its line.
pub const COMMANDS: &str = "commands";
const TITLE: &str = "Commands agents may run here";
const ABOUT: &str = "Added by you. Agents and project files can't change this list.";
const NONE_YET: &str = "No command yet.";
const ALWAYS: [&str; 2] = [
    "Always allowed: cargo check, test, clippy, fmt --check,",
    "read-only git and file search.",
];
const LABEL: &str = "Command you allow";
const HOW: &str = "One program and its arguments. No shell reads it.";
/// What the window sends for its keys. The one that takes a line is of the
/// page of the field, where the only line goes back.
const ADD: &str = "add";
const REMOVE: &str = "remove";
const KEEP: &str = "keep";
const BACK: &str = "back";
const CHOOSE_KEY: &str = "<CR>";
/// Between a command and since when it is allowed.
const GAP: usize = 3;
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 72;
const HEIGHT: u8 = 60;

/// A command of the list.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Allowed {
    command: String,
    /// In seconds since 1970.
    since: u64,
}

/// What the daemon answers to every call here.
#[derive(Deserialize)]
struct List {
    commands: Vec<Allowed>,
}

/// What the window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Page {
    List,
    /// The field for a new command.
    Add {
        /// Why the last one isn't allowed, and what it was.
        problem: Option<(String, String)>,
    },
}

/// What a line of the window is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Text,
    /// The command with this index.
    Command(usize),
    Back,
}

struct Open {
    view: u64,
    /// The columns of the window, when Ruvi says them.
    cols: Option<u16>,
    socket: Daemon,
    root: PathBuf,
    keys: KeysConfig,
    commands: Vec<Allowed>,
    page: Page,
    /// Ruvi may still show the lines from before, so no key counts.
    busy: bool,
}

impl Open {
    /// Each line, with what it is, and where the field goes.
    fn lines(&self) -> (Vec<(Vec<Span>, Row)>, Option<usize>) {
        let text = |text: &str, style| (vec![span(text, style)], Row::Text);
        let blank = || text("", Style::Normal);
        let mut lines = vec![blank()];
        match &self.page {
            Page::List => {
                lines.extend([text(ABOUT, Style::Muted), blank()]);
                if self.commands.is_empty() {
                    lines.push(text(NONE_YET, Style::Normal));
                }
                lines.extend(self.commands());
                lines.push(blank());
                lines.extend(ALWAYS.map(|line| text(line, Style::Muted)));
                (lines, None)
            }
            Page::Add { problem } => {
                if let Some((problem, wrote)) = problem {
                    let problem = format!("Not allowed: {}", show_hidden(problem));
                    let wrote = format!("You wrote: {}", show_hidden(wrote));
                    lines.push(text(&problem, Style::Error));
                    lines.extend([text(&wrote, Style::Muted), blank()]);
                }
                let field = lines.len();
                lines.extend([blank(), text(HOW, Style::Muted), blank()]);
                lines.push((vec![span("Back to the list", Style::Normal)], Row::Back));
                (lines, Some(field))
            }
        }
    }

    /// One line for each command. It is never cut: agents run all of it.
    fn commands(&self) -> impl Iterator<Item = (Vec<Span>, Row)> {
        let now = now();
        let since = |one: &Allowed| age(one.since, now);
        let widest = |widths: &mut dyn Iterator<Item = usize>| widths.max().unwrap_or(0);
        let times = widest(&mut self.commands.iter().map(|one| fit::width(&since(one))));
        let longest = widest(&mut self.commands.iter().map(|one| fit::width(&one.command)));
        let room = self.cols.map_or(longest, |cols| {
            usize::from(cols).saturating_sub(times + GAP).min(longest)
        });
        self.commands.iter().enumerate().map(move |(at, one)| {
            let command = fit::pad(&show_hidden(&one.command), room);
            let since = format!("{:GAP$}{}", "", age(one.since, now));
            let line = vec![span(command, Style::Normal), span(since, Style::Muted)];
            (line, Row::Command(at))
        })
    }

    fn view(&self) -> View {
        let (lines, field) = self.lines();
        let (lines, rows): (Vec<_>, Vec<_>) = lines.into_iter().unzip();
        let keys = match self.page {
            Page::List => {
                let mut shown = vec![view_key(&self.keys.add_command, ADD, "add")];
                if !self.commands.is_empty() {
                    shown.push(view_key(&self.keys.remove_command, REMOVE, "remove"));
                }
                shown
            }
            Page::Add { .. } => vec![view_key(CHOOSE_KEY, BACK, "back")],
        };
        View {
            kind: ViewKind::Float,
            title: Some(TITLE.to_owned()),
            lines,
            width: Some(WIDTH),
            height: Some(HEIGHT),
            list: true,
            field: field.map(|at| ViewField {
                label: LABEL.to_owned(),
                mask: None,
                at: Some(at),
            }),
            selectable: Some(choices(&rows, |row| *row == Row::Text)),
            keys,
            ..View::default()
        }
    }

    fn update(&self) -> UiUpdateParams {
        UiUpdateParams {
            view: ViewId(self.view),
            content: self.view(),
        }
    }

    /// The command on `line` of the list.
    fn command(&self, line: Option<usize>) -> Option<String> {
        let (lines, _) = self.lines();
        match lines.get(line?)?.1 {
            Row::Command(at) => Some(self.commands.get(at)?.command.clone()),
            Row::Text | Row::Back => None,
        }
    }
}

impl FloatState for Open {
    fn view_id(&self) -> ViewId {
        ViewId(self.view)
    }

    fn set_view_id(&mut self, id: ViewId) {
        self.view = id.0;
    }

    fn cols(&self) -> Option<u16> {
        self.cols
    }

    fn set_cols(&mut self, cols: Option<u16>) {
        self.cols = cols;
    }

    fn render(&mut self) -> View {
        self.view()
    }
}

/// The question before `command` is removed. No key says yes at once, and
/// closing it keeps the command.
fn question(command: &str) -> UiConfirmParams {
    let command = show_hidden(command);
    let choice = |id: &str, label: &str, shortcut| ConfirmChoice {
        id: id.to_owned(),
        label: label.to_owned(),
        shortcut,
    };
    UiConfirmParams {
        title: "Remove this command?".to_owned(),
        message: cut_chars(
            &format!("{command}\n\nAgents will have to ask again before running it."),
            DIALOG_MESSAGE_LIMIT,
        ),
        choices: vec![
            choice(KEEP, "Keep it", Some('k')),
            choice(REMOVE, "Remove", None),
        ],
        kind: ConfirmKind::Caution,
        cancel_id: Some(KEEP.to_owned()),
        default_id: Some(KEEP.to_owned()),
        approve_id: None,
        chat: None,
    }
}

/// The window, when it is open.
#[derive(Clone, Default)]
pub struct CommandsView(Arc<Mutex<Option<Open>>>);

async fn call(
    socket: &Daemon,
    method: &'static str,
    root: &PathBuf,
    command: &str,
) -> Result<Vec<Allowed>, String> {
    let params = json!({ "repoPath": root, "command": command });
    let answer = ask(socket, method, params).await?;
    let list = serde_json::from_value::<List>(answer).map_err(|err| err.to_string())?;
    Ok(list.commands)
}

impl CommandsView {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the window for the project at `root`.
    pub async fn show(&self, host: &Host, socket: Daemon, root: PathBuf, keys: KeysConfig) {
        let commands = match call(&socket, "access/list", &root, "").await {
            Ok(commands) => commands,
            Err(problem) => return tell(host, Level::Error, problem).await,
        };
        let open = Open {
            view: 0,
            cols: None,
            socket,
            root,
            keys,
            commands,
            page: Page::List,
            busy: false,
        };
        if let Some((view, cols)) = singleton_float::show(&self.0, host, open).await {
            self.lay_out(host, view.0, cols);
        }
    }

    /// Takes a `ui/resized`.
    pub fn resized(&self, host: &Host, params: &Value) {
        if let Ok(params) = serde_json::from_value::<UiResizedParams>(params.clone()) {
            self.lay_out(host, params.view.0, params.cols);
        }
    }

    /// Draws the window again for `cols` columns, when `view` is its own and
    /// that changes a line.
    fn lay_out(&self, host: &Host, view: u64, cols: u16) {
        let mut open = self.lock();
        let Some(shown) = open.as_mut().filter(|open| open.view == view) else {
            return;
        };
        let before = shown.view().lines;
        shown.cols = Some(cols);
        if shown.view().lines == before {
            return;
        }
        let (this, host) = (self.clone(), host.clone());
        tokio::spawn(async move { this.draw(&host, view).await });
    }

    /// Takes a `ui/key`. `false` when it isn't of this window.
    pub fn key(&self, host: &Host, params: &Value) -> bool {
        let Ok(UiKeyParams {
            view: ViewId(view),
            action,
            line,
        }) = serde_json::from_value(params.clone())
        else {
            return false;
        };
        let mut open = self.lock();
        let Some(open) = open.as_mut().filter(|open| open.view == view) else {
            return false;
        };
        let removed = match (&open.page, action.as_str()) {
            _ if open.busy => return true,
            (Page::List, ADD) => {
                open.page = Page::Add { problem: None };
                None
            }
            (Page::Add { .. }, BACK) => {
                open.page = Page::List;
                None
            }
            (Page::List, REMOVE) => match open.command(line) {
                Some(command) => Some(command),
                None => return true,
            },
            _ => return true,
        };
        open.busy = true;
        let (this, host) = (self.clone(), host.clone());
        tokio::spawn(async move {
            match removed {
                Some(command) => this.remove(&host, view, command).await,
                None => this.draw(&host, view).await,
            }
        });
        true
    }

    /// Removes `command` when the user says yes.
    async fn remove(&self, host: &Host, view: u64, command: String) {
        let answer = host
            .request::<_, UiConfirmResult>(methods::UI_CONFIRM, &question(&command))
            .await;
        let yes = matches!(answer, Ok(result) if result.choice.as_deref() == Some(REMOVE));
        if yes {
            self.change(host, view, "access/remove", command).await;
        } else {
            self.draw(host, view).await;
        }
    }

    /// Takes the text of the field. `false` when it isn't of this window.
    pub fn submitted(&self, host: &Host, params: &Value) -> bool {
        let Ok(UiFieldSubmitParams {
            view: ViewId(view),
            text,
        }) = serde_json::from_value(params.clone())
        else {
            return false;
        };
        let mut open = self.lock();
        let Some(open) = open.as_mut().filter(|open| open.view == view) else {
            return false;
        };
        if open.busy || !matches!(open.page, Page::Add { .. }) {
            return true;
        }
        open.busy = true;
        let (this, host) = (self.clone(), host.clone());
        tokio::spawn(async move { this.change(&host, view, "access/add", text).await });
        true
    }

    /// Has the daemon add or remove `command`, and shows the new list.
    async fn change(&self, host: &Host, view: u64, method: &'static str, command: String) {
        let about = {
            let open = self.lock();
            let open = open.as_ref().filter(|open| open.view == view);
            open.map(|open| (open.socket.clone(), open.root.clone()))
        };
        let Some((socket, root)) = about else {
            return;
        };
        let changed = call(&socket, method, &root, &command).await;
        let mut failed = None;
        if let Some(open) = self.lock().as_mut().filter(|open| open.view == view) {
            match (changed, &open.page) {
                (Ok(commands), _) => {
                    open.commands = commands;
                    open.page = Page::List;
                }
                (Err(problem), Page::Add { .. }) => {
                    let problem = Some((problem, command));
                    open.page = Page::Add { problem };
                }
                (Err(problem), Page::List) => failed = Some(problem),
            }
        }
        if let Some(problem) = failed {
            tell(host, Level::Error, problem).await;
        }
        self.draw(host, view).await;
    }

    /// Draws the window `view` as it is now, while it is open. Then its keys
    /// count again.
    async fn draw(&self, host: &Host, view: u64) {
        let update = {
            let open = self.lock();
            let open = open.as_ref().filter(|open| open.view == view);
            open.map(Open::update)
        };
        if let Some(update) = update {
            let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
        }
        if let Some(open) = self.lock().as_mut().filter(|open| open.view == view) {
            open.busy = false;
        }
    }

    /// Takes a `ui/closed`. Whether it was this window.
    pub fn closed(&self, params: &Value) -> bool {
        let closed = serde_json::from_value(params.clone());
        closed.is_ok_and(|ViewRef { view: ViewId(view) }| {
            self.lock().take_if(|open| open.view == view).is_some()
        })
    }
}

async fn tell(host: &Host, level: Level, message: String) {
    crate::plugin::show(host, true, level, message).await;
}

#[cfg(test)]
#[path = "commands_view_tests.rs"]
mod tests;
