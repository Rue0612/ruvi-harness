//! Tells the user what happened to the teams (harness decision `0097`): one
//! message in Ruvi when it happens. The user chooses of what, in
//! `notices_view`; the pending list has what waits in any case.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::notices::Saved;
use ruvi_plugin_sdk::protocol::Level;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::json;

use crate::chat::one_line;
use crate::daemon::Daemon;
use crate::models_view::ask;
use crate::team_list::{Goal, GoalState, Teams};
use crate::team_waits::Waits;

/// Longest message, in characters: Ruvi shows it on one line.
const MAX_MESSAGE: usize = 160;
/// The kind of a plan in the pending list.
const PLAN: &str = "plan";

/// What the user was told, or could see when Ruvi started.
#[derive(Default)]
pub struct Told(Option<Known>);

#[derive(Default)]
struct Known {
    waits: HashSet<(String, String)>,
    done: HashSet<String>,
    /// How many times the test of each task failed.
    failed: HashMap<(String, String), usize>,
}

/// The test of a task that failed again.
#[derive(Debug, PartialEq, Eq)]
pub struct Failed {
    task: String,
    before: usize,
    now: usize,
}

/// What is new since the last time.
#[derive(Debug, Default)]
pub struct Happened {
    pub waits: Vec<Waits>,
    /// The names of the goals that ended with all their tasks accepted.
    done: Vec<String>,
    failed: Vec<Failed>,
}

impl Told {
    /// What is new in the teams of `root`, where `waits` is what waits for
    /// the user. The first time nothing is.
    pub fn take(&mut self, teams: &Teams, root: &Path, mut waits: Vec<Waits>) -> Happened {
        let goals = || teams.goals.iter().filter(|goal| goal.repo_root == root);
        let name = |waits: &Waits| (waits.item.kind.clone(), waits.item.id.clone());
        let is_done = |goal: &&Goal| goal.state == GoalState::Done;
        let tasks = goals().flat_map(|goal| goal.tasks.iter().map(move |task| (goal, task)));
        let failed = tasks.map(|(goal, task)| {
            let id = (goal.id.clone(), task.id.clone());
            (id, task.failed.unwrap_or_default())
        });
        let now = Known {
            waits: waits.iter().map(name).collect(),
            done: goals().filter(is_done).map(|g| g.id.clone()).collect(),
            failed: failed.collect(),
        };
        let Some(before) = self.0.replace(now) else {
            return Happened::default();
        };
        waits.retain(|waits| !before.waits.contains(&name(waits)));
        let done = goals().filter(|goal| is_done(goal) && !before.done.contains(&goal.id));
        let mut failed: Vec<Failed> = Vec::new();
        for goal in goals() {
            for task in &goal.tasks {
                let id = (goal.id.clone(), task.id.clone());
                let before = before.failed.get(&id).copied().unwrap_or_default();
                let now = task.failed.unwrap_or_default();
                if now > before {
                    let task = task.id.clone();
                    failed.push(Failed { task, before, now });
                }
            }
        }
        Happened {
            waits,
            done: done.map(|goal| goal.name.clone()).collect(),
            failed,
        }
    }
}

/// The first of `all`, and how many more there are.
fn message(all: &[String]) -> Option<String> {
    let first = cut_chars(&one_line(all.first()?), MAX_MESSAGE);
    Some(match all.len() {
        1 => first,
        many => format!("{first} (and {} more)", many - 1),
    })
}

impl Happened {
    fn is_empty(&self) -> bool {
        self.waits.is_empty() && self.done.is_empty() && self.failed.is_empty()
    }

    /// The messages for a user who chose `saved`.
    fn messages(&self, saved: Saved) -> Vec<(Level, String)> {
        let told = |plan: bool| {
            let its = self
                .waits
                .iter()
                .filter(move |w| (w.item.kind == PLAN) == plan);
            its.map(|waits| match waits.item.place.as_str() {
                "" => waits.item.text.clone(),
                place => format!("{} ({place})", waits.item.text),
            })
            .collect::<Vec<_>>()
        };
        let mut all = Vec::new();
        if saved.needs_you {
            all.extend(message(&told(false)).map(|text| (Level::Warn, text)));
        }
        if saved.plan {
            all.extend(message(&told(true)).map(|text| (Level::Warn, text)));
        }
        if let Some(after) = saved.failing {
            let reached = self
                .failed
                .iter()
                .filter(|f| f.before < after && f.now >= after);
            let texts = reached.map(|failed| {
                let times = if failed.now == 1 { "time" } else { "times" };
                format!("{}: its test failed {} {times}", failed.task, failed.now)
            });
            let texts: Vec<_> = texts.collect();
            all.extend(message(&texts).map(|text| (Level::Warn, text)));
        }
        if saved.done {
            let texts = self.done.iter().map(|goal| format!("{goal}: done"));
            let texts: Vec<_> = texts.collect();
            all.extend(message(&texts).map(|text| (Level::Info, text)));
        }
        all
    }

    /// Shows the messages that the user chose, if there are any.
    pub async fn tell(&self, host: &Host, socket: &Daemon) {
        if self.is_empty() {
            return;
        }
        // Asked each time: another Ruvi may have changed it.
        let saved = ask(socket, "notice/list", json!({})).await;
        let saved = saved.and_then(|answer| {
            serde_json::from_value::<Saved>(answer).map_err(|err| err.to_string())
        });
        match saved {
            Ok(saved) => {
                for (level, text) in self.messages(saved) {
                    crate::plugin::show(host, true, level, text).await;
                }
            }
            Err(problem) => eprintln!("ruvi-harness: cannot tell what happened: {problem}"),
        }
    }
}

#[cfg(test)]
#[path = "notices_tests.rs"]
mod tests;
