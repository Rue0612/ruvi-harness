//! Puts the work of a card in the project's plan, in a window: as a new task,
//! or as one that is there and nobody works on (harness decision `0132`).
//!
//! Nothing is saved before the user picks a line.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_plugin_sdk::protocol::{
    Level, Span, Style, UiKeyParams, View, ViewId, ViewKind, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Serialize;
use serde_json::{Value, json};

use crate::daemon::Daemon;
use crate::mode::{span, view_key};
use crate::models_view::ask;
use crate::roadmap_cards::Status;
use crate::singleton_float::{self, FloatState};

/// What a card with work sends to open the window.
pub const KEEP: &str = "keep";
/// What the window sends for the key that picks a line.
const PICK: &str = "pick";
const PICK_KEY: &str = "<CR>";
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 60;
const HEIGHT: u8 = 50;
/// Between the parts of a line.
const GAP: &str = "  ";
/// Told when there is nothing to pick.
const NOTHING: &str = "the plan has no task that nobody works on; send the agent a message first";

/// Who does the work of a card, as `roadmap/keep` takes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Worker {
    /// An agent of no team, by its id.
    Agent(String),
    /// A team, by the id of its goal.
    Goal(String),
}

/// The work of a card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Work {
    pub root: PathBuf,
    pub worker: Worker,
    /// What a new task for it is called. None before its first message.
    pub name: Option<String>,
    /// The id of its team, when it has only one.
    pub team: Option<String>,
    /// The id of the task that it is in the plan.
    pub task: Option<String>,
}

/// A task that nobody works on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FreeTask {
    pub id: String,
    pub number: Option<String>,
    pub name: String,
    pub status: Status,
}

/// What the cards of the tab offer.
#[derive(Clone, Debug, Default)]
pub struct Keeps {
    /// The work of each card that has one, by the card's id.
    pub works: HashMap<String, Work>,
    pub free: Vec<FreeTask>,
}

/// What a line of the window does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Choice {
    /// A new task with this name.
    New(String),
    /// The task with this id.
    Task(String),
    NoTask,
}

struct Row {
    choice: Choice,
    line: Vec<Span>,
}

/// The line that the user picked, to save.
#[derive(Debug, PartialEq, Eq)]
pub struct Picked {
    work: Work,
    choice: Choice,
}

/// The lines for `work`: what is only for it, then the `free` tasks.
fn rows(work: &Work, free: &[FreeTask]) -> Vec<Row> {
    let own = |choice, name: &str, about: &str| Row {
        choice,
        line: vec![
            span(name, Style::Accent),
            span(format!("{GAP}{about}"), Style::Normal),
        ],
    };
    let first = match (&work.task, &work.name) {
        (Some(_), _) => Some(own(Choice::NoTask, "No task", "this work is new again")),
        (None, Some(name)) => Some(own(Choice::New(name.clone()), "New task", name)),
        (None, None) => None,
    };
    let task = |task: &FreeTask| {
        let mut line = Vec::new();
        if let Some(number) = &task.number {
            line.push(span(format!("{number}{GAP}"), Style::Muted));
        }
        line.push(span(&*task.name, Style::Normal));
        let status = task.status.column().to_lowercase();
        line.push(span(format!("{GAP}{status}"), Style::Muted));
        let choice = Choice::Task(task.id.clone());
        Row { choice, line }
    };
    first.into_iter().chain(free.iter().map(task)).collect()
}

/// The open window.
struct Open {
    view: ViewId,
    work: Work,
    rows: Vec<Row>,
}

impl FloatState for Open {
    fn view_id(&self) -> ViewId {
        self.view
    }

    fn set_view_id(&mut self, id: ViewId) {
        self.view = id;
    }

    fn render(&mut self) -> View {
        View {
            kind: ViewKind::Float,
            title: Some(self.work.title().to_owned()),
            width: Some(WIDTH),
            height: Some(HEIGHT),
            list: true,
            lines: self.rows.iter().map(|row| row.line.clone()).collect(),
            keys: vec![view_key(PICK_KEY, PICK, "choose")],
            ..View::default()
        }
    }
}

impl Work {
    fn title(&self) -> &'static str {
        if self.task.is_some() {
            "Change its task"
        } else {
            "Keep in the plan"
        }
    }

    /// What the card's menu calls it.
    pub fn label(&self) -> String {
        self.title().to_lowercase()
    }
}

impl Picked {
    /// Has the daemon save it. The open tab hears of it from there.
    pub async fn save(self, socket: &Daemon) -> Result<(), String> {
        let Self { work, choice } = self;
        let mut params = json!({ "repoPath": work.root, "worker": work.worker });
        let method = match choice {
            Choice::New(name) => {
                params["name"] = json!(name);
                params["team"] = json!(work.team);
                "roadmap/keep"
            }
            Choice::Task(id) => {
                params["task"] = json!(id);
                "roadmap/link"
            }
            Choice::NoTask => "roadmap/link",
        };
        ask(socket, method, params).await.map(|_| ())
    }
}

/// The window, when it is open.
#[derive(Clone, Default)]
pub struct KeepView {
    open: Arc<Mutex<Option<Open>>>,
}

impl KeepView {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the window for `work`.
    pub async fn show(&self, host: &Host, work: Work, free: Vec<FreeTask>) {
        let rows = rows(&work, &free);
        if rows.is_empty() {
            return crate::plugin::show(host, true, Level::Info, NOTHING.to_owned()).await;
        }
        let view = ViewId(0);
        let _ = singleton_float::show(&self.open, host, Open { view, work, rows }).await;
    }

    /// Takes a `ui/key`: closes the window and returns what the user picked.
    pub fn key(&self, host: &Host, params: &Value) -> Option<Picked> {
        let UiKeyParams {
            view, action, line, ..
        } = serde_json::from_value(params.clone()).ok()?;
        let line = line?;
        let its = |open: &mut Open| open.view == view && action == PICK && line < open.rows.len();
        let mut open = self.lock().take_if(its)?;
        let host = host.clone();
        tokio::spawn(async move {
            let _ = host
                .request::<_, Value>(methods::UI_CLOSE, &ViewRef { view })
                .await;
        });
        let choice = open.rows.swap_remove(line).choice;
        Some(Picked {
            work: open.work,
            choice,
        })
    }

    /// Takes a `ui/closed`.
    pub fn closed(&self, params: &Value) {
        if let Ok(ViewRef { view }) = serde_json::from_value(params.clone()) {
            self.lock().take_if(|open| open.view == view);
        }
    }
}

#[cfg(test)]
#[path = "roadmap_keep_tests.rs"]
mod tests;
