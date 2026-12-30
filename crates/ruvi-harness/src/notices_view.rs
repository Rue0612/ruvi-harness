//! The window where the user chooses what to be told of (harness decision
//! `0097`), opened from the home. The daemon keeps the choices.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::notices::{Choice, Saved};
use ruvi_plugin_sdk::protocol::{
    HomeItem, HomeItemKind, Level, Span, Style, UiKeyParams, UiResizedParams, UiUpdateParams, View,
    ViewId, ViewKind, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::daemon::Daemon;
use crate::fit;
use crate::mode::{span, view_key};
use crate::models_view::ask;
use crate::singleton_float::{self, FloatState};

/// What the menu sends for its line.
pub const NOTICES: &str = "notices";
/// What the window sends for the keys that change a line, and those keys.
const CHANGE: &str = "change";
const CHOOSE_KEY: &str = "<CR>";
const CHANGE_KEY: &str = "<Space>";
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 70;
const HEIGHT: u8 = 60;
const TITLE: &str = "Notify me when";
/// Columns of the parts of a line.
const NAME_COLUMNS: usize = 27;
const ABOUT_COLUMNS: usize = 24;

/// What each line is, with what it is about.
const ROWS: [(&str, &str); 4] = [
    ("An agent needs you", "a question or a review"),
    ("A plan waits for your yes", "no agent starts yet"),
    ("A goal is done", "all tasks accepted"),
    ("A test keeps failing", ""),
];

/// `tries` as text: `after 1 try`, `after 3 tries`.
fn after(tries: usize) -> String {
    let unit = if tries == 1 { "try" } else { "tries" };
    format!("after {tries} {unit}")
}

/// What each line says now.
fn values(saved: Saved) -> [Span; ROWS.len()] {
    let on = |on| if on { span("on", Style::Ok) } else { off() };
    let failing = saved
        .failing
        .map_or_else(off, |n| span(after(n), Style::Warn));
    [on(saved.needs_you), on(saved.plan), on(saved.done), failing]
}

fn off() -> Span {
    span("off", Style::Muted)
}

/// How many are on, for the home's menu.
pub fn count_on(saved: Saved) -> String {
    let on = [
        saved.needs_you,
        saved.plan,
        saved.done,
        saved.failing.is_some(),
    ];
    let count = on.iter().filter(|on| **on).count();
    format!("{count} of {} on", on.len())
}

/// The menu's line, with `key`.
pub(crate) fn line(key: &str, told: &str) -> HomeItem {
    HomeItem {
        key: key.to_owned(),
        desc: "Notifications".to_owned(),
        kind: HomeItemKind::Action,
        action: NOTICES.to_owned(),
        note: told.to_owned(),
        note_style: Style::Muted,
    }
}

/// The lines of the window, in one of `cols` columns.
fn lines(saved: Saved, tries: &[usize], cols: Option<u16>) -> Vec<Vec<Span>> {
    let values = values(saved);
    let longest = values.iter().map(|value| fit::width(&value.text)).max();
    let whole = NAME_COLUMNS + ABOUT_COLUMNS + longest.unwrap_or(0);
    let has_about = cols.is_none_or(|cols| usize::from(cols) >= whole);
    let rows = ROWS.iter().zip(values);
    let mut lines: Vec<Vec<Span>> = rows
        .map(|((name, about), value)| {
            let mut line = vec![span(fit::column(name, NAME_COLUMNS), Style::Normal)];
            if has_about {
                line.push(span(fit::column(about, ABOUT_COLUMNS), Style::Muted));
            }
            line.push(value);
            line
        })
        .collect();
    let choices: Vec<String> = tries.iter().map(ToString::to_string).collect();
    for text in [
        String::new(),
        format!(
            "Failing: Enter or Space goes through off, {} tries.",
            choices.join(", ")
        ),
        format!(
            "From config.toml: notify_after_tries = [{}]",
            choices.join(", ")
        ),
        String::new(),
        "What needs you stays in Pending, even when this is off.".to_owned(),
    ] {
        lines.push(vec![span(text, Style::Muted)]);
    }
    lines
}

/// What the key does on line `at`: the next value, and off after the last.
fn next(saved: Saved, tries: &[usize], at: usize) -> Option<Choice> {
    Some(match at {
        0 => Choice::NeedsYou {
            on: !saved.needs_you,
        },
        1 => Choice::Plan { on: !saved.plan },
        2 => Choice::Done { on: !saved.done },
        3 => {
            let now = saved.failing.unwrap_or(0);
            let after = tries.iter().copied().find(|n| *n > now);
            Choice::Failing { after }
        }
        _ => return None,
    })
}

struct Open {
    view: u64,
    /// The columns of the window, when Ruvi says them.
    cols: Option<u16>,
    socket: Daemon,
    tries: Vec<usize>,
    saved: Saved,
}

impl Open {
    fn list(&self) -> View {
        View {
            kind: ViewKind::Float,
            title: Some(TITLE.to_owned()),
            lines: lines(self.saved, &self.tries, self.cols),
            width: Some(WIDTH),
            height: Some(HEIGHT),
            list: true,
            cursor: None,
            // The rows; the notes under them take no cursor.
            selectable: Some((0..ROWS.len()).collect()),
            field: None,
            copy: None,
            keys: vec![
                view_key(CHOOSE_KEY, CHANGE, "change"),
                view_key(CHANGE_KEY, CHANGE, "change"),
            ],
        }
    }

    fn update(&self) -> UiUpdateParams {
        UiUpdateParams {
            view: ViewId(self.view),
            content: self.list(),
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
        self.list()
    }
}

/// The window, when it is open.
#[derive(Clone, Default)]
pub struct NoticesView {
    open: Arc<Mutex<Option<Open>>>,
    /// One change at a time, so that each starts from the last.
    changing: Arc<tokio::sync::Mutex<()>>,
}

async fn saved(socket: &Daemon, method: &'static str, params: Value) -> Result<Saved, String> {
    let answer = ask(socket, method, params).await?;
    serde_json::from_value(answer).map_err(|err| err.to_string())
}

impl NoticesView {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the window. `tries` are the choices for a failing test.
    pub async fn show(&self, host: &Host, socket: Daemon, tries: Vec<usize>) {
        let saved = match saved(&socket, "notice/list", json!({})).await {
            Ok(saved) => saved,
            Err(problem) => return tell(host, Level::Warn, problem).await,
        };
        let open = Open {
            view: 0,
            cols: None,
            socket,
            tries,
            saved,
        };
        if let Some((view, cols)) = singleton_float::show(&self.open, host, open).await {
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
        let update = {
            let mut open = self.lock();
            let Some(shown) = open.as_mut().filter(|o| o.view == view) else {
                return;
            };
            let before = shown.list().lines;
            shown.cols = Some(cols);
            if shown.list().lines == before {
                return;
            }
            shown.update()
        };
        let host = host.clone();
        tokio::spawn(async move {
            let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
        });
    }

    /// Takes a `ui/key` of this window: the line to change. `None` when it
    /// isn't its own, or on a line that has nothing to change.
    pub fn key(&self, params: &Value) -> Option<usize> {
        let UiKeyParams {
            view: ViewId(view),
            action,
            line,
        } = serde_json::from_value(params.clone()).ok()?;
        let open = self.lock();
        open.as_ref().filter(|o| o.view == view)?;
        line.filter(|at| action == CHANGE && *at < ROWS.len())
    }

    /// Has the daemon take the next value of line `at`, and shows it.
    pub async fn set(&self, host: &Host, at: usize) {
        let _one = self.changing.lock().await;
        let wanted = self.lock().as_ref().and_then(|open| {
            let choice = next(open.saved, &open.tries, at)?;
            Some((open.socket.clone(), choice))
        });
        let Some((socket, choice)) = wanted else {
            return;
        };
        let now = match saved(&socket, "notice/set", json!(choice)).await {
            Ok(now) => now,
            Err(problem) => return tell(host, Level::Warn, problem).await,
        };
        let update = self.lock().as_mut().map(|open| {
            open.saved = now;
            open.update()
        });
        if let Some(update) = update {
            let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
        }
    }

    /// Takes a `ui/closed`.
    pub fn closed(&self, params: &Value) {
        if let Ok(ViewRef { view: ViewId(view) }) = serde_json::from_value(params.clone()) {
            self.lock().take_if(|o| o.view == view);
        }
    }
}

async fn tell(host: &Host, level: Level, message: String) {
    crate::plugin::show(host, true, level, message).await;
}

#[cfg(test)]
#[path = "notices_view_tests.rs"]
mod tests;
