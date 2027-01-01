//! The window of what the agents of a project used (harness flight recorder
//! design): all its chats together, each of them, and more about the one the
//! cursor is on.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ruvi_harnessd::chat_stats::ChatStats;
use ruvi_plugin_sdk::protocol::{Level, Style, View, ViewId, ViewKind};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::daemon::Daemon;
use crate::mode::span;
use crate::models_view::ask;
use crate::singleton_float::{self, FloatState};
use crate::stats_rows::{FIRST, details, table};

const TITLE: &str = "What the agents used";
const NONE_YET: &str = "Nothing yet. The numbers of a chat show here after its first answer.";
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 80;
const HEIGHT: u8 = 80;

#[derive(Deserialize)]
struct List {
    chats: Vec<ChatStats>,
}

async fn fetch(socket: &Daemon, root: PathBuf) -> Result<Vec<ChatStats>, String> {
    let answer = ask(socket, "stats/list", json!({ "repoPath": root })).await?;
    let list = serde_json::from_value::<List>(answer).map_err(|err| err.to_string())?;
    Ok(list.chats)
}

struct Open {
    view: u64,
    /// The columns of the window, when Ruvi says them.
    cols: Option<u16>,
    chats: Vec<ChatStats>,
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
        let window = View {
            kind: ViewKind::Float,
            title: Some(TITLE.to_owned()),
            width: Some(WIDTH),
            height: Some(HEIGHT),
            ..View::default()
        };
        if self.chats.is_empty() {
            return View {
                lines: vec![vec![span(NONE_YET, Style::Normal)]],
                ..window
            };
        }
        let lines = table(&self.chats, self.cols);
        View {
            list: true,
            selectable: Some((FIRST..lines.len()).collect()),
            cursor: Some(FIRST),
            details: details(&self.chats),
            lines,
            ..window
        }
    }
}

/// The window, when it is open.
#[derive(Clone, Default)]
pub struct StatsView {
    open: Arc<Mutex<Option<Open>>>,
}

impl StatsView {
    /// Opens the window for the project at `root`.
    pub async fn show(&self, host: &Host, socket: Daemon, root: PathBuf) {
        let chats = match fetch(&socket, root).await {
            Ok(chats) => chats,
            Err(problem) => return crate::plugin::show(host, true, Level::Error, problem).await,
        };
        let open = Open {
            view: 0,
            cols: None,
            chats,
        };
        if let Some((view, cols)) = singleton_float::show(&self.open, host, open).await {
            singleton_float::lay_out(&self.open, host, view, cols);
        }
    }

    /// Takes a `ui/resized`.
    pub fn resized(&self, host: &Host, params: &Value) {
        singleton_float::resized(&self.open, host, params);
    }

    /// Takes a `ui/closed`.
    pub fn closed(&self, params: &Value) {
        singleton_float::closed(&self.open, params);
    }
}

#[cfg(test)]
#[path = "stats_view_tests.rs"]
mod tests;
