//! The window of spending limits (harness decision `0057`): opened from the
//! home, a chat or a card of the map. The daemon keeps the limits.

use crate::daemon::Daemon;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::config::KeysConfig;
use ruvi_plugin_sdk::protocol::{
    Level, UiKeyParams, UiResizedParams, UiUpdateParams, View, ViewId, ViewKind, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::limits_rows::{Figure, Limits, Row, Screen, Whose, current_row, limits, pick, title};
use crate::mode::{choices, view_key};
use crate::models_view::ask;
use crate::singleton_float::{self, FloatState};

/// What the window sends for the key that takes a line.
const CHOOSE: &str = "choose";
/// The key that does.
const CHOOSE_KEY: &str = "<CR>";
/// What it sends to go back.
const BACK: &str = "back";
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 70;
const HEIGHT: u8 = 70;
const TITLE: &str = "Spending limits";

/// The agent the window was opened for, from its chat or its card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub root: PathBuf,
    pub id: String,
}

/// The new value of one limit.
#[derive(Debug, PartialEq, Eq)]
pub struct Set {
    pub whose: Whose,
    pub figure: Figure,
    pub cap: Option<u64>,
}

struct Open {
    view: u64,
    /// The columns of the window, when Ruvi says them.
    cols: Option<u16>,
    socket: Daemon,
    back: String,
    agent: Option<Agent>,
    limits: Limits,
    /// Whose values are listed; `None` for the list of limits.
    at: Option<Whose>,
    /// Which figure was last edited in the current sub-view, to keep focus on it.
    focus: Option<Figure>,
    rows: Vec<Row>,
}

impl Open {
    fn screen(&self) -> Screen {
        match self.at {
            Some(whose) => pick(&self.limits, whose),
            None => limits(&self.limits, self.cols),
        }
    }

    /// Row index of the current cap in `pick()`, preferring the last-edited figure.
    fn current_cap_row(&self) -> Option<usize> {
        let whose = self.at?;
        let order = match self.focus {
            Some(Figure::Tokens) => [Figure::Tokens, Figure::Cost],
            _ => [Figure::Cost, Figure::Tokens],
        };
        order.into_iter().find_map(|figure| {
            let target = current_row(&self.limits, whose, figure)?;
            self.rows.iter().position(|row| *row == target)
        })
    }

    /// The window as it is now, keeping what each line does.
    fn list(&mut self) -> View {
        let Screen { lines, rows } = self.screen();
        let selectable = choices(&rows, |row| *row == Row::Text);
        self.rows = rows;
        let cursor = self
            .current_cap_row()
            .or_else(|| self.rows.iter().position(|row| *row != Row::Text));
        let mut keys = vec![view_key(CHOOSE_KEY, CHOOSE, "choose")];
        if self.at.is_some() {
            keys.push(view_key(&self.back, BACK, "back"));
        }
        View {
            kind: ViewKind::Float,
            title: Some(self.at.map_or(TITLE, title).to_owned()),
            lines,
            width: Some(WIDTH),
            height: Some(HEIGHT),
            list: true,
            cursor,
            selectable: Some(selectable),
            keys,
            ..View::default()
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
pub struct LimitsView {
    open: Arc<Mutex<Option<Open>>>,
}

fn parse(answer: Value) -> Result<Limits, String> {
    serde_json::from_value(answer).map_err(|err| err.to_string())
}

/// The params that name `agent`, when the window is about one.
fn about(agent: Option<&Agent>) -> Value {
    agent.map_or_else(
        || json!({}),
        |agent| json!({ "repoPath": agent.root, "id": agent.id }),
    )
}

impl LimitsView {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the window.
    pub async fn show(&self, host: &Host, socket: Daemon, keys: KeysConfig, agent: Option<Agent>) {
        let limits = ask(&socket, "limit/list", about(agent.as_ref())).await;
        let limits = match limits.and_then(parse) {
            Ok(limits) => limits,
            Err(problem) => return tell(host, Level::Warn, problem).await,
        };
        let open = Open {
            view: 0,
            cols: None,
            socket,
            back: keys.back,
            agent,
            limits,
            at: None,
            focus: None,
            rows: Vec::new(),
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
            let before = shown.screen().lines;
            shown.cols = Some(cols);
            if shown.screen().lines == before {
                return;
            }
            let content = View {
                // It stays where the user moved it.
                cursor: None,
                ..shown.list()
            };
            UiUpdateParams {
                view: ViewId(view),
                content,
            }
        };
        let host = host.clone();
        tokio::spawn(async move {
            let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
        });
    }

    /// Takes a `ui/key` of this window. `None` when it isn't its own, or
    /// when the window only moves.
    pub fn key(&self, host: &Host, params: &Value) -> Option<Set> {
        let UiKeyParams {
            view: ViewId(view),
            action,
            line,
        } = serde_json::from_value(params.clone()).ok()?;
        let mut open = self.lock();
        let shown = open.as_mut().filter(|o| o.view == view)?;
        let row = line.and_then(|line| shown.rows.get(line)).copied();
        match (action.as_str(), row) {
            (CHOOSE, Some(Row::Open(whose))) => {
                shown.at = Some(whose);
                shown.focus = None;
            }
            (CHOOSE, Some(Row::Pick(figure, cap))) => {
                let whose = shown.at?;
                return Some(Set { whose, figure, cap });
            }
            (BACK, _) if shown.at.is_some() => {
                shown.at = None;
                shown.focus = None;
            }
            _ => return None,
        }
        let update = UiUpdateParams {
            view: ViewId(view),
            content: shown.list(),
        };
        let host = host.clone();
        tokio::spawn(async move {
            let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
        });
        None
    }

    /// Has the daemon take the new limit, and shows the list again.
    pub async fn set(&self, host: &Host, set: Set) {
        let target = self.lock().as_ref().map(|open| {
            let params = about(open.agent.as_ref());
            (open.socket.clone(), params)
        });
        let Some((socket, mut params)) = target else {
            return;
        };
        params["for"] = json!(set.whose);
        params["figure"] = json!(set.figure);
        params["cap"] = json!(set.cap);
        let told = keep(&socket, params).await;
        let limits = match told {
            Ok(limits) => limits,
            Err(problem) => return tell(host, Level::Warn, problem).await,
        };
        let update = self.lock().as_mut().map(|open| {
            open.limits = limits;
            open.focus = Some(set.figure);
            UiUpdateParams {
                view: ViewId(open.view),
                content: open.list(),
            }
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

async fn keep(socket: &Daemon, params: Value) -> Result<Limits, String> {
    ask(socket, "limit/set", params).await.and_then(parse)
}

async fn tell(host: &Host, level: Level, message: String) {
    crate::plugin::show(host, true, level, message).await;
}

#[cfg(test)]
#[path = "limits_view_tests.rs"]
mod tests;
