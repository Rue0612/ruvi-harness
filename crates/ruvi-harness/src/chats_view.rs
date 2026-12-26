//! The list of the project's saved chats in a window (harness decision
//! `0024`): `<CR>` goes on with one, and a key deletes one at once.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ruvi_harnessd::client::DaemonClient;
use ruvi_plugin_sdk::protocol::{
    Level, Span, Style, UiKeyParams, UiUpdateParams, View, ViewId, ViewKind, ViewRef, methods,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::chat_output::clean;
use crate::mode::{span, view_key};
use ruvi_plugin_sdk::tokio::host::Host;

/// What the window sends for the key that opens a chat.
const OPEN: &str = "open";
/// The key that does.
const OPEN_KEY: &str = "<CR>";
/// What it sends for the key that deletes one.
const DELETE: &str = "delete";
/// After a delete, how long the window takes no other: Vim users press `dd`
/// to delete one line.
const DELETE_PAUSE: Duration = Duration::from_millis(400);
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 70;
const HEIGHT: u8 = 50;
/// Columns between the parts of a line.
const GAP: usize = 2;
/// Told when there is nothing to list.
const NONE: &str = "no saved chats";
/// In the place of the first message while there is none.
const NO_MESSAGE: &str = "no message yet";
/// In the place of the age of a chat whose agent runs.
const RUNNING: &str = "running";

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
    pub socket: PathBuf,
    /// The key that deletes a chat.
    pub delete_key: String,
}

/// The open window.
struct Open {
    view: ViewId,
    source: Source,
    /// The chat on each of its lines.
    ids: Vec<String>,
    /// A chat is being deleted, so the lines may move.
    deleting: bool,
}

/// The window, when it is open.
#[derive(Clone, Default)]
pub struct ChatsView {
    open: Arc<Mutex<Option<Open>>>,
}

/// How long ago `used` was, in seconds since 1970.
fn age(used: u64, now: u64) -> String {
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

/// One line for each chat: its agent, when it was used, and its first
/// message.
fn lines(chats: &[Saved], now: u64) -> Vec<Vec<Span>> {
    let when = |chat: &Saved| {
        if chat.running {
            RUNNING.to_owned()
        } else {
            age(chat.last_used, now)
        }
    };
    let widest = |of: &dyn Fn(&Saved) -> usize| chats.iter().map(of).max().unwrap_or(0) + GAP;
    let ids = widest(&|chat| chat.id.chars().count());
    let whens = widest(&|chat| when(chat).chars().count());
    let line = |chat: &Saved| {
        let style = if chat.running {
            Style::Info
        } else {
            Style::Muted
        };
        vec![
            span(format!("{:ids$}", chat.id), Style::Normal),
            span(format!("{:whens$}", when(chat)), style),
            match &chat.title {
                Some(title) => span(clean(title).replace('\n', " "), Style::Normal),
                None => span(NO_MESSAGE, Style::Muted),
            },
        ]
    };
    chats.iter().map(line).collect()
}

fn list(chats: &[Saved], source: &Source) -> View {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    View {
        kind: ViewKind::Float,
        title: Some("Chats".to_owned()),
        width: Some(WIDTH),
        height: Some(HEIGHT),
        list: true,
        lines: lines(chats, now.unwrap_or_default().as_secs()),
        keys: vec![
            view_key(OPEN_KEY, OPEN, "continue"),
            view_key(&source.delete_key, DELETE, "delete"),
        ],
    }
}

/// Calls `method` with `params`, off the message loop.
async fn call(source: &Source, method: &'static str, params: Value) -> Result<Value, String> {
    let client = DaemonClient::new(&source.socket);
    let called = tokio::task::spawn_blocking(move || {
        client.call(method, &params).map_err(|err| err.to_string())
    });
    called.await.unwrap_or_else(|err| Err(err.to_string()))
}

/// The project's chats, the one used last first.
async fn fetch(source: &Source) -> Result<Vec<Saved>, String> {
    let mut listed = call(source, "chat/list", json!({ "repoPath": source.root })).await?;
    serde_json::from_value(listed["chats"].take()).map_err(|err| err.to_string())
}

async fn delete(source: &Source, id: &str) -> Result<(), String> {
    let params = json!({ "repoPath": source.root, "id": id });
    call(source, "chat/delete", params).await.map(|_| ())
}

fn ids(chats: Vec<Saved>) -> Vec<String> {
    chats.into_iter().map(|chat| chat.id).collect()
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
        let view = list(&chats, &source);
        match host.request::<_, ViewRef>(methods::UI_OPEN, &view).await {
            Ok(ViewRef { view }) => {
                *self.lock() = Some(Open {
                    view,
                    source,
                    ids: ids(chats),
                    deleting: false,
                });
            }
            Err(err) => tell(host, Level::Error, err.message).await,
        }
    }

    /// Takes a `ui/key`: deletes the chat, or closes the window and returns
    /// the chat to go on with.
    pub fn key(&self, host: &Host, params: &Value) -> Option<String> {
        let UiKeyParams { view, action, line } = serde_json::from_value(params.clone()).ok()?;
        let mut open = self.lock();
        let shown = open.as_mut().filter(|o| o.view == view && !o.deleting)?;
        let id = shown.ids.get(line?)?.clone();
        let host = host.clone();
        match action.as_str() {
            OPEN => {
                *open = None;
                tokio::spawn(async move { close(&host, view).await });
                Some(id)
            }
            DELETE => {
                shown.deleting = true;
                let (window, source) = (self.clone(), shown.source.clone());
                tokio::spawn(async move { window.delete(&host, view, &source, &id).await });
                None
            }
            _ => None,
        }
    }

    /// Deletes chat `id` and shows what is left.
    async fn delete(&self, host: &Host, view: ViewId, source: &Source, id: &str) {
        let deleted = delete(source, id).await;
        let left = fetch(source).await;
        match left {
            Ok(chats) if chats.is_empty() => {
                self.closed(&json!({ "view": view }));
                close(host, view).await;
            }
            Ok(chats) => {
                let content = list(&chats, source);
                let update = UiUpdateParams { view, content };
                let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
                if let Some(open) = self.lock().as_mut().filter(|o| o.view == view) {
                    open.ids = ids(chats);
                }
            }
            // The daemon is gone: the lines stay, and each key says so.
            Err(_) => {}
        }
        if let Err(problem) = deleted {
            tell(host, Level::Warn, problem).await;
        }
        tokio::time::sleep(DELETE_PAUSE).await;
        if let Some(open) = self.lock().as_mut().filter(|o| o.view == view) {
            open.deleting = false;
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
