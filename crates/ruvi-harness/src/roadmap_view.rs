//! The tab with the plan of the project, as a map and as a board (harness
//! decision `0113`). Ruvi draws both and goes between them.
//!
//! It is read again each time the user opens it or goes to it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_plugin_sdk::protocol::{
    ConfirmChoice, ConfirmKind, Level, UiConfirmParams, UiConfirmResult, methods,
};
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents_map_cards::{MAX_TEXT, count};
use crate::daemon::Daemon;
use crate::models_view::ask;
use crate::roadmap_cards::{IMPORT, READ, Row, cards, texts};

/// The tab's title.
const TITLE: &str = "Plan";
const TASKS_FILE: &str = "TASKS.md";
const ADD: &str = "add";
const CANCEL: &str = "cancel";
/// Most stages that the question names.
const MAX_STAGES_SAID: usize = 10;

/// What a problem shows to the user.
type Told = (Level, String);

/// The project whose plan it is, and its daemon.
#[derive(Clone)]
pub struct Source {
    pub root: PathBuf,
    pub socket: Daemon,
}

struct Open {
    flow: u64,
    source: Source,
    /// All the text of each task, by its card.
    texts: HashMap<String, String>,
}

/// The plugin's plan tab: one at a time, or none.
#[derive(Clone, Default)]
pub struct RoadmapView {
    open: Arc<Mutex<Option<Open>>>,
}

#[derive(Deserialize)]
struct FlowRef {
    flow: u64,
}

#[derive(Deserialize)]
struct Read {
    tasks: Vec<Row>,
}

/// What `roadmap/import` offers.
#[derive(Deserialize)]
struct Offer {
    text: String,
    from: String,
    added: usize,
    tasks: Vec<Row>,
}

fn warn(problem: String) -> Told {
    (Level::Warn, problem)
}

impl Source {
    async fn call<T: for<'de> Deserialize<'de>>(
        &self,
        method: &'static str,
        mut params: Value,
    ) -> Result<T, Told> {
        params["repoPath"] = json!(self.root);
        let answer = ask(&self.socket, method, params).await.map_err(warn)?;
        serde_json::from_value(answer).map_err(|err| warn(err.to_string()))
    }

    async fn read(&self) -> Result<Vec<Row>, Told> {
        let read: Read = self.call("roadmap/read", json!({})).await?;
        Ok(read.tasks)
    }
}

fn project_name(root: &Path) -> String {
    let name = root.file_name().unwrap_or(root.as_os_str());
    name.to_string_lossy().into_owned()
}

impl RoadmapView {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the plan, or goes to the open one with what it says now.
    pub async fn open(&self, host: &Host, source: Source) -> Result<(), Told> {
        let rows = source.read().await?;
        let open = self.lock().as_ref().map(|open| open.flow);
        if let Some(flow) = open {
            self.show(host, flow, &source, &rows).await?;
            let focus = json!({ "flow": flow });
            let went = host.request::<_, Value>(methods::UI_FLOW_FOCUS, &focus);
            return went.await.map(|_| ()).map_err(|err| refused(&err));
        }
        let mut params = cards(&project_name(&source.root), &rows);
        params["title"] = json!(TITLE);
        // A Ruvi without boards shows the map only.
        params["layout"] = json!("around");
        params["mode"] = json!("map");
        let opened = host.request(methods::UI_FLOW_OPEN, &params).await;
        let FlowRef { flow } = opened.map_err(|err| refused(&err))?;
        *self.lock() = Some(Open {
            flow,
            source,
            texts: texts(&rows),
        });
        Ok(())
    }

    /// Shows `rows` in the open tab.
    async fn show(
        &self,
        host: &Host,
        flow: u64,
        source: &Source,
        rows: &[Row],
    ) -> Result<(), Told> {
        let mut params = cards(&project_name(&source.root), rows);
        params["flow"] = json!(flow);
        if let Some(open) = self.lock().as_mut().filter(|open| open.flow == flow) {
            open.texts = texts(rows);
        }
        let updated = host.request::<_, Value>(methods::UI_FLOW_UPDATE, &params);
        updated.await.map(|_| ()).map_err(|err| refused(&err))
    }

    /// Takes a `ui/flow/closed`.
    pub fn closed(&self, params: &Value) {
        self.lock().take_if(|open| params["flow"] == open.flow);
    }

    /// Takes a `ui/flow/action`. `false` when it is of another flow.
    pub fn action(&self, host: &Host, params: &Value) -> bool {
        let (flow, source, text) = match self.lock().as_ref() {
            Some(open) if params["flow"] == open.flow => {
                let node = params["node"].as_str().unwrap_or_default();
                (
                    open.flow,
                    open.source.clone(),
                    open.texts.get(node).cloned(),
                )
            }
            _ => return false,
        };
        let (view, host) = (self.clone(), host.clone());
        let action = params["action"].as_str().unwrap_or_default().to_owned();
        tokio::spawn(async move {
            let said = match action.as_str() {
                IMPORT => view.import(&host, flow, &source).await,
                READ => Ok(text),
                _ => Ok(None),
            };
            let (level, said) = match said {
                Ok(None) => return,
                Ok(Some(said)) => (Level::Info, said),
                Err(problem) => problem,
            };
            crate::plugin::show(&host, true, level, said).await;
        });
        true
    }

    /// Shows the tasks of the project's list that the plan doesn't have, and adds
    /// them with the user's yes. Returns what to tell, if anything.
    async fn import(
        &self,
        host: &Host,
        flow: u64,
        source: &Source,
    ) -> Result<Option<String>, Told> {
        let offer: Offer = source.call("roadmap/import", json!({})).await?;
        if offer.added == 0 {
            return Ok(Some(format!("{TASKS_FILE} has no new tasks for the plan")));
        }
        let question = question(&offer);
        let answer = host.request::<_, UiConfirmResult>(methods::UI_CONFIRM, &question);
        let answer = answer.await.map_err(|err| refused(&err))?;
        if answer.choice.as_deref() != Some(ADD) {
            return Ok(None);
        }
        let change = json!({ "text": offer.text, "from": offer.from });
        let written: Read = source.call("roadmap/write", change).await?;
        self.show(host, flow, source, &written.tasks).await?;
        let added = count(offer.added, "task");
        Ok(Some(format!("{added} added to the plan")))
    }
}

fn refused(err: &HostError) -> Told {
    (
        Level::Error,
        format!("cannot show the plan: {}", err.message),
    )
}

/// Says how many tasks `offer` adds to each stage. Ruvi has the user read a
/// question to its end, so it doesn't name hundreds of tasks.
fn question(offer: &Offer) -> UiConfirmParams {
    let new = &offer.tasks[offer.tasks.len().saturating_sub(offer.added)..];
    let mut stages: Vec<(&str, usize)> = Vec::new();
    for row in new {
        let stage = row.task.stage();
        match stages.iter_mut().find(|(known, _)| *known == stage) {
            Some((_, tasks)) => *tasks += 1,
            None => stages.push((stage, 1)),
        }
    }
    let said = stages.iter().take(MAX_STAGES_SAID);
    let said = said.map(|(stage, tasks)| format!("{tasks} in {}", cut_chars(stage, MAX_TEXT)));
    let mut lines = vec![format!(
        "From {TASKS_FILE}. What the plan has stays as it is."
    )];
    lines.extend(said);
    if stages.len() > MAX_STAGES_SAID {
        let rest = stages[MAX_STAGES_SAID..].iter().map(|(_, tasks)| tasks);
        lines.push(format!("{} in other stages", rest.sum::<usize>()));
    }
    let choice = |id: &str, label: &str| ConfirmChoice {
        id: id.to_owned(),
        label: label.to_owned(),
        shortcut: None,
    };
    UiConfirmParams {
        title: format!("Add {} to the plan?", count(offer.added, "task")),
        message: lines.join("\n"),
        choices: vec![choice(CANCEL, "Cancel"), choice(ADD, "Add")],
        kind: ConfirmKind::Plain,
        cancel_id: Some(CANCEL.to_owned()),
        default_id: None,
        approve_id: Some(ADD.to_owned()),
        chat: None,
    }
}

#[cfg(test)]
#[path = "roadmap_view_tests.rs"]
mod tests;
