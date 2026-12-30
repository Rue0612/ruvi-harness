//! The list of the project's saved chats in a window (harness decision
//! `0024`): `<CR>` goes on with one, and a key deletes one after confirmation.

use crate::daemon::Daemon;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use ruvi_harnessd::agent_confirm::DIALOG_MESSAGE_LIMIT;
use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::client::ClientError;

use crate::daemon::DaemonClient;
use ruvi_plugin_sdk::protocol::{
    ConfirmChoice, ConfirmKind, Level, Span, Style, UiConfirmParams, UiConfirmResult, UiKeyParams,
    UiResizedParams, UiUpdateParams, View, ViewId, ViewKind, ViewRef, methods,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::chat_output::clean;
use crate::fit;
use crate::mode::{span, view_key};
use crate::singleton_float::{self, FloatState};
use ruvi_plugin_sdk::tokio::host::Host;

/// What the window sends for the key that opens a chat.
const OPEN: &str = "open";
/// The key that does.
const OPEN_KEY: &str = "<CR>";
/// What it sends for the key that deletes one.
const DELETE: &str = "delete";
/// Choice id that cancels chat deletion; also what closing the dialog picks.
const CANCEL_CHOICE: &str = "cancel";
/// Choice id that confirms deleting an idle chat.
const DELETE_CHOICE: &str = "delete";
/// Choice id that confirms stopping a running agent and deleting its chat.
const STOP_AND_DELETE_CHOICE: &str = "stop_and_delete";
/// Longest title Ruvi's `ui/confirm` dialog accepts, in characters.
const DIALOG_TITLE_LIMIT: usize = 80;
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 70;
const HEIGHT: u8 = 50;
/// Columns between the parts of a line.
const GAP: usize = 2;
/// A title is never cut to less.
const LEAST_TITLE_COLUMNS: usize = 12;
/// Told when there is nothing to list.
const NONE: &str = "no saved chats";
/// In the place of the first message while there is none.
const NO_MESSAGE: &str = "no message yet";
/// In the place of the age of a chat whose agent runs.
const RUNNING: &str = "running";
/// Permanent deletion warning for an idle saved chat.
const IDLE_DELETE_WARNING: &str = "This permanently deletes the chat history and agent memory.";
/// Permanent deletion warning for a running saved chat.
const RUNNING_DELETE_WARNING: &str = "This agent is currently running. Stopping it ends its session and permanently deletes the chat history and agent memory.";

/// One saved chat, as `chat/list` has it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    id: String,
    title: Option<String>,
    last_used: u64,
    running: bool,
}

/// Whose chats a window lists.
#[derive(Clone, Debug)]
pub struct Source {
    /// The project.
    pub root: PathBuf,
    /// `daemon.sock`.
    pub socket: Daemon,
    /// The key that deletes a chat.
    pub delete_key: String,
}

/// The open window.
struct Open {
    view: ViewId,
    /// The columns of the window, when Ruvi says them.
    cols: Option<u16>,
    source: Source,
    /// The chat on each of its lines.
    chats: Vec<Saved>,
    /// A confirmation dialog or delete request is in flight.
    busy: bool,
}

impl FloatState for Open {
    fn view_id(&self) -> ViewId {
        self.view
    }
    fn set_view_id(&mut self, id: ViewId) {
        self.view = id;
    }
    fn cols(&self) -> Option<u16> {
        self.cols
    }
    fn set_cols(&mut self, cols: Option<u16>) {
        self.cols = cols;
    }
    fn render(&mut self) -> View {
        list(&self.chats, &self.source, self.cols)
    }
}

/// Resets `Open.busy` when a delete confirmation or request finishes.
struct BusyGuard {
    window: ChatsView,
    view: ViewId,
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        if let Some(open) = self.window.lock().as_mut().filter(|o| o.view == self.view) {
            open.busy = false;
        }
    }
}

/// The window, when it is open.
#[derive(Clone, Default)]
pub struct ChatsView {
    open: Arc<Mutex<Option<Open>>>,
}

/// How long ago `used` was, in seconds since 1970.
pub(crate) fn age(used: u64, now: u64) -> String {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    match now.saturating_sub(used) {
        ..MINUTE => "just now".to_owned(),
        past @ ..HOUR => format!("{} min ago", past / MINUTE),
        past @ ..DAY => format!("{} h ago", past / HOUR),
        past => format!("{} d ago", past / DAY),
    }
}

/// Single-line sanitized title, or [`NO_MESSAGE`] when there is none.
fn display_title(title: Option<&str>) -> String {
    match title {
        Some(title) => clean(title).replace('\n', " "),
        None => NO_MESSAGE.to_owned(),
    }
}

/// One line for each chat: its agent, when it was used, and its first
/// message, cut to the `cols` columns of the window when Ruvi says them.
fn lines(chats: &[Saved], now: u64, cols: Option<u16>) -> Vec<Vec<Span>> {
    let when = |chat: &Saved| {
        if chat.running {
            RUNNING.to_owned()
        } else {
            age(chat.last_used, now)
        }
    };
    let widest = |of: &dyn Fn(&Saved) -> usize| chats.iter().map(of).max().unwrap_or(0) + GAP;
    let ids = widest(&|chat| fit::width(&chat.id));
    let whens = widest(&|chat| fit::width(&when(chat)));
    let room = cols.map_or(usize::MAX, |cols| {
        let room = usize::from(cols).saturating_sub(ids + whens);
        room.max(LEAST_TITLE_COLUMNS)
    });
    let line = |chat: &Saved| {
        let style = if chat.running {
            Style::Info
        } else {
            Style::Muted
        };
        vec![
            span(fit::pad(&chat.id, ids), Style::Normal),
            span(fit::pad(&when(chat), whens), style),
            span(
                fit::cut_end(&display_title(chat.title.as_deref()), room),
                if chat.title.is_some() {
                    Style::Normal
                } else {
                    Style::Muted
                },
            ),
        ]
    };
    chats.iter().map(line).collect()
}

/// Seconds since 1970.
pub(crate) fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

fn list(chats: &[Saved], source: &Source, cols: Option<u16>) -> View {
    View {
        kind: ViewKind::Float,
        title: Some("Chats".to_owned()),
        width: Some(WIDTH),
        height: Some(HEIGHT),
        list: true,
        lines: lines(chats, now(), cols),
        keys: vec![
            view_key(OPEN_KEY, OPEN, "continue"),
            view_key(&source.delete_key, DELETE, "delete"),
        ],
        ..View::default()
    }
}

/// Builds a fail-closed `ui/confirm` dialog for deleting `chat`.
fn delete_dialog(chat: &Saved, running: bool) -> (UiConfirmParams, &'static str) {
    let (title_text, confirm_id, confirm_label, warning) = if running {
        (
            format!("Stop and delete chat {}?", chat.id),
            STOP_AND_DELETE_CHOICE,
            "Stop and delete",
            RUNNING_DELETE_WARNING,
        )
    } else {
        (
            format!("Delete chat {}?", chat.id),
            DELETE_CHOICE,
            "Delete",
            IDLE_DELETE_WARNING,
        )
    };
    let header = format!("Chat: {}\nTitle: ", chat.id);
    let footer = format!("\n\n{warning}");
    let fixed_len = header.chars().count() + footer.chars().count();
    let title_budget = DIALOG_MESSAGE_LIMIT.saturating_sub(fixed_len);
    let safe_title = cut_chars(&display_title(chat.title.as_deref()), title_budget);
    let message = cut_chars(
        &format!("{header}{safe_title}{footer}"),
        DIALOG_MESSAGE_LIMIT,
    );
    let params = UiConfirmParams {
        title: cut_chars(&title_text, DIALOG_TITLE_LIMIT),
        message,
        choices: vec![
            ConfirmChoice {
                id: CANCEL_CHOICE.to_owned(),
                label: "Cancel".to_owned(),
                shortcut: Some('c'),
            },
            ConfirmChoice {
                id: confirm_id.to_owned(),
                label: confirm_label.to_owned(),
                // No single-letter shortcut on the destructive action so stray
                // typing (or a Vim `dd`) cannot confirm deletion.
                shortcut: None,
            },
        ],
        kind: ConfirmKind::Danger,
        cancel_id: Some(CANCEL_CHOICE.to_owned()),
        default_id: Some(CANCEL_CHOICE.to_owned()),
        // No key says yes to a delete: it takes `j` and `<CR>`.
        approve_id: None,
        chat: None,
    };
    (params, confirm_id)
}

/// Turns a daemon client error into a user-facing message without leaking
/// filesystem paths or internal Rust error details.
fn format_client_error(err: &ClientError) -> String {
    match err {
        ClientError::NotRunning(_) => "the harness's service is not running".to_owned(),
        ClientError::Stopped => "the harness's service stopped before it answered".to_owned(),
        ClientError::DaemonError { message, .. } => message.clone(),
        ClientError::MalformedResponse | ClientError::Io(_) | ClientError::Json(_) => {
            "could not communicate with the harness's service".to_owned()
        }
    }
}

/// Calls `method` with `params`, off the message loop.
async fn call(source: &Source, method: &'static str, params: Value) -> Result<Value, String> {
    let client = DaemonClient::new(&source.socket);
    let called = tokio::task::spawn_blocking(move || {
        client
            .call(method, &params)
            .map_err(|err| format_client_error(&err))
    });
    called
        .await
        .unwrap_or_else(|_| Err("daemon request was interrupted".to_owned()))
}

/// The project's chats, the one used last first.
async fn fetch(source: &Source) -> Result<Vec<Saved>, String> {
    let mut listed = call(source, "chat/list", json!({ "repoPath": source.root })).await?;
    serde_json::from_value(listed["chats"].take())
        .map_err(|_| "invalid response from the harness's service".to_owned())
}

async fn delete(source: &Source, id: &str, stop_if_running: bool) -> Result<(), String> {
    let params = json!({
        "repoPath": source.root,
        "id": id,
        "stopIfRunning": stop_if_running,
    });
    call(source, "chat/delete", params).await.map(|_| ())
}

/// Asks the user to confirm deleting `chat`. Fail-closed: returns `true` only
/// when the user explicitly selects the destructive choice.
async fn confirm_delete(host: &Host, chat: &Saved, running: bool) -> bool {
    let (dialog, expected_choice) = delete_dialog(chat, running);
    let answer = host
        .request::<_, UiConfirmResult>(methods::UI_CONFIRM, &dialog)
        .await;
    matches!(answer, Ok(result) if result.choice.as_deref() == Some(expected_choice))
}

async fn close(host: &Host, view: ViewId) {
    let _ = host
        .request::<_, Value>(methods::UI_CLOSE, &ViewRef { view })
        .await;
}

async fn tell(host: &Host, level: Level, message: String) {
    crate::plugin::show(host, true, level, message).await;
}

impl ChatsView {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the window on the chats of `source`.
    pub async fn show(&self, host: &Host, source: Source) {
        let chats = match fetch(&source).await {
            Ok(chats) if chats.is_empty() => {
                return tell(host, Level::Info, NONE.to_owned()).await;
            }
            Ok(chats) => chats,
            Err(problem) => return tell(host, Level::Warn, problem).await,
        };
        let open = Open {
            view: ViewId(0),
            cols: None,
            source,
            chats,
            busy: false,
        };
        if let Some((view, cols)) = singleton_float::show(&self.open, host, open).await {
            self.lay_out(host, view, cols);
        }
    }

    /// Takes a `ui/resized`.
    pub fn resized(&self, host: &Host, params: &Value) {
        if let Ok(params) = UiResizedParams::deserialize(params) {
            self.lay_out(host, params.view, params.cols);
        }
    }

    /// Draws the window again for `cols` columns, when `view` is its own and
    /// that changes a line.
    fn lay_out(&self, host: &Host, view: ViewId, cols: u16) {
        let content = {
            let mut open = self.lock();
            let Some(shown) = open.as_mut().filter(|o| o.view == view) else {
                return;
            };
            let now = now();
            let before = lines(&shown.chats, now, shown.cols);
            shown.cols = Some(cols);
            if lines(&shown.chats, now, shown.cols) == before {
                return;
            }
            list(&shown.chats, &shown.source, shown.cols)
        };
        let (host, update) = (host.clone(), UiUpdateParams { view, content });
        tokio::spawn(async move {
            let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
        });
    }

    /// Takes a `ui/key`: prompts to delete the chat, or closes the window and
    /// returns the chat to go on with.
    pub fn key(&self, host: &Host, params: &Value) -> Option<String> {
        let UiKeyParams { view, action, line } = serde_json::from_value(params.clone()).ok()?;
        let mut open = self.lock();
        let shown = open.as_mut().filter(|o| o.view == view && !o.busy)?;
        let chat = shown.chats.get(line?)?.clone();
        let host = host.clone();
        match action.as_str() {
            OPEN => {
                *open = None;
                tokio::spawn(async move { close(&host, view).await });
                Some(chat.id)
            }
            DELETE => {
                shown.busy = true;
                let (window, source) = (self.clone(), shown.source.clone());
                tokio::spawn(async move {
                    window.confirm_and_delete(&host, view, &source, chat).await;
                });
                None
            }
            _ => None,
        }
    }

    /// Confirms deletion of `chat`, deletes it (stopping a running agent when
    /// confirmed), and refreshes or closes the window.
    async fn confirm_and_delete(&self, host: &Host, view: ViewId, source: &Source, chat: Saved) {
        let _guard = BusyGuard {
            window: self.clone(),
            view,
        };
        if !confirm_delete(host, &chat, chat.running).await {
            return;
        }
        let mut deleted = delete(source, &chat.id, chat.running).await;
        // If the chat became active after `chat/list`, re-prompt with
        // "Stop and delete" so the user can stop and delete in one flow.
        if !chat.running
            && deleted
                .as_ref()
                .is_err_and(|problem| problem.contains("is in use"))
        {
            if !confirm_delete(host, &chat, true).await {
                return;
            }
            deleted = delete(source, &chat.id, true).await;
        }
        self.refresh_after_delete(host, view, source, &chat.id, deleted)
            .await;
    }

    /// Refreshes the list after a delete attempt, or closes the stale float
    /// with a warning if refreshing fails.
    async fn refresh_after_delete(
        &self,
        host: &Host,
        view: ViewId,
        source: &Source,
        id: &str,
        deleted: Result<(), String>,
    ) {
        match fetch(source).await {
            Ok(chats) if chats.is_empty() => {
                self.closed(&json!({ "view": view }));
                close(host, view).await;
                if let Err(problem) = deleted {
                    tell(host, Level::Warn, problem).await;
                }
            }
            Ok(chats) => {
                let cols = self.lock().as_ref().and_then(|open| open.cols);
                let content = list(&chats, source, cols);
                let update = UiUpdateParams { view, content };
                let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
                if let Some(open) = self.lock().as_mut().filter(|o| o.view == view) {
                    open.chats = chats;
                }
                if let Err(problem) = deleted {
                    tell(host, Level::Warn, problem).await;
                }
            }
            Err(_) => {
                self.closed(&json!({ "view": view }));
                close(host, view).await;
                let message = match deleted {
                    Ok(()) => {
                        format!("Deleted chat `{id}`, but could not refresh the saved chats list.")
                    }
                    Err(problem) => format!(
                        "Could not delete chat `{id}` ({problem}) and could not refresh the saved chats list."
                    ),
                };
                tell(host, Level::Warn, message).await;
            }
        }
    }

    /// Takes a `ui/closed`.
    pub fn closed(&self, params: &Value) {
        if let Ok(ViewRef { view }) = ViewRef::deserialize(params) {
            self.lock().take_if(|o| o.view == view);
        }
    }
}

#[cfg(test)]
#[path = "chats_view_tests.rs"]
mod tests;
