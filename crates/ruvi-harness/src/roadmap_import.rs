//! The plan of the project as its daemon has it, and the copy of the tasks of
//! `TASKS.md` to it, after the user's yes (harness decision `0111`).

use std::path::PathBuf;

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_plugin_sdk::protocol::{
    ConfirmChoice, ConfirmKind, Level, UiConfirmParams, UiConfirmResult, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents_map_cards::{MAX_TEXT, count};
use crate::daemon::Daemon;
use crate::models_view::ask;
use crate::roadmap_cards::{Decisions, Row};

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

impl Source {
    async fn call<T: for<'de> Deserialize<'de>>(
        &self,
        method: &'static str,
        mut params: Value,
    ) -> Result<T, String> {
        params["repoPath"] = json!(self.root);
        let answer = ask(&self.socket, method, params).await?;
        serde_json::from_value(answer).map_err(|err| err.to_string())
    }

    /// The tasks of the plan.
    pub async fn read(&self) -> Result<Vec<Row>, String> {
        let read: Read = self.call("roadmap/read", json!({})).await?;
        Ok(read.tasks)
    }

    /// The project's decisions (decision `0129`).
    pub async fn decisions(&self) -> Result<Decisions, String> {
        self.call("roadmap/decisions", json!({})).await
    }

    /// Shows the tasks of the project's list that the plan doesn't have, and
    /// adds them with the user's yes. Returns what to tell, if anything.
    pub async fn import(&self, host: &Host) -> Result<Option<String>, Told> {
        let warn = |problem| (Level::Warn, problem);
        let offer: Offer = self.call("roadmap/import", json!({})).await.map_err(warn)?;
        if offer.added == 0 {
            return Ok(Some(format!("{TASKS_FILE} has no new tasks for the plan")));
        }
        let question = question(&offer);
        let answer = host.request::<_, UiConfirmResult>(methods::UI_CONFIRM, &question);
        let answer = answer.await.map_err(|err| {
            let problem = format!("cannot ask about the plan: {}", err.message);
            (Level::Error, problem)
        })?;
        if answer.choice.as_deref() != Some(ADD) {
            return Ok(None);
        }
        // The daemon tells the open tab that the plan changed.
        let change = json!({ "text": offer.text, "from": offer.from });
        let _: Read = self.call("roadmap/write", change).await.map_err(warn)?;
        let added = count(offer.added, "task");
        Ok(Some(format!("{added} added to the plan")))
    }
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
#[path = "roadmap_import_tests.rs"]
mod tests;
