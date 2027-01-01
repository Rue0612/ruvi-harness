//! The window of what the agents of a project used (harness flight recorder
//! design): all its chats together, each of them, and more about the one the
//! cursor is on.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ruvi_harnessd::chat_stats::ChatStats;
use ruvi_harnessd::plan_left::PlanLeft;
use ruvi_plugin_sdk::protocol::{Level, Style, UiUpdateParams, View, ViewId, ViewKind, methods};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::daemon::Daemon;
use crate::mode::span;
use crate::models_view::ask;
use crate::plan_rows;
use crate::singleton_float::{self, FloatState};
use crate::stats_rows::{BEFORE_FIRST, details, table};

const TITLE: &str = "What the agents used";
const NONE_YET: &str = "Nothing yet. The numbers of a chat show here after its first answer.";
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 80;
const HEIGHT: u8 = 80;
/// Its height with what is left of a plan in it.
const HEIGHT_WITH_PLANS: u8 = 90;

#[derive(Deserialize)]
struct Plans {
    plans: Vec<PlanLeft>,
}

#[derive(Deserialize)]
struct List {
    chats: Vec<ChatStats>,
}

async fn fetch(socket: &Daemon, root: PathBuf) -> Result<Vec<ChatStats>, String> {
    let answer = ask(socket, "stats/list", json!({ "repoPath": root })).await?;
    let list = serde_json::from_value::<List>(answer).map_err(|err| err.to_string())?;
    Ok(list.chats)
}

/// What is left of the user's plans. Without an answer, as from an older
/// daemon, the window only shows what was used.
async fn fetch_plans(socket: &Daemon) -> Vec<PlanLeft> {
    let answer = ask(socket, "plan/left", json!({})).await;
    let plans = answer
        .ok()
        .and_then(|answer| serde_json::from_value::<Plans>(answer).ok());
    plans.map_or_else(Vec::new, |answer| answer.plans)
}

struct Open {
    view: u64,
    /// The columns of the window, when Ruvi says them.
    cols: Option<u16>,
    chats: Vec<ChatStats>,
    plans: Vec<PlanLeft>,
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
        let height = if self.plans.is_empty() {
            HEIGHT
        } else {
            HEIGHT_WITH_PLANS
        };
        let mut lines = plan_rows::lines(&self.plans, self.cols);
        let window = View {
            kind: ViewKind::Float,
            title: Some(TITLE.to_owned()),
            width: Some(WIDTH),
            height: Some(height),
            ..View::default()
        };
        if self.chats.is_empty() {
            lines.push(vec![span(NONE_YET, Style::Normal)]);
            return View { lines, ..window };
        }
        let first = lines.len() + BEFORE_FIRST;
        lines.extend(table(&self.chats, self.cols));
        View {
            list: true,
            selectable: Some((first..lines.len()).collect()),
            cursor: Some(first),
            details: details(&self.chats, first),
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
            plans: Vec::new(),
        };
        if let Some((view, cols)) = singleton_float::show(&self.open, host, open).await {
            singleton_float::lay_out(&self.open, host, view, cols);
        }
        let Some(view) = singleton_float::lock(&self.open)
            .as_ref()
            .map(FloatState::view_id)
        else {
            return;
        };
        let (this, host) = (self.clone(), host.clone());
        tokio::spawn(async move { this.add_plans(&host, &socket, view).await });
    }

    /// Asks what is left of the plans, which takes a moment, and adds it to
    /// `view` if it is still open.
    async fn add_plans(&self, host: &Host, socket: &Daemon, view: ViewId) {
        let plans = fetch_plans(socket).await;
        if plans.is_empty() {
            return;
        }
        let content = {
            let mut open = singleton_float::lock(&self.open);
            let Some(shown) = open.as_mut().filter(|open| open.view_id() == view) else {
                return;
            };
            shown.plans = plans;
            // The lines moved down, and the cursor goes to the first choice.
            shown.render()
        };
        let update = UiUpdateParams { view, content };
        let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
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
