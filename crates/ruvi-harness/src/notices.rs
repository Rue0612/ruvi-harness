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

/// A snapshot of what is known, ready to commit once alerts are delivered.
pub struct Snapshot(Known);

/// The test of a task that failed again.
#[derive(Debug, PartialEq, Eq)]
pub struct Failed {
    goal: String,
    team: Option<String>,
    task: String,
    test: String,
    before: usize,
    now: usize,
}

impl Failed {
    fn format(&self) -> String {
        let times = if self.now == 1 { "time" } else { "times" };
        let where_ = match &self.team {
            Some(team) if !team.trim().is_empty() => format!("{} ({})", self.goal, team.trim()),
            _ => self.goal.clone(),
        };
        let test = self.test.trim();
        if test.is_empty() {
            format!("{where_}: {} test failed {} {times}", self.task, self.now)
        } else {
            format!("{where_}: test {test} failed {} {times}", self.now)
        }
    }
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
    /// Computes what is new in the teams of `root`, where `waits` is what
    /// waits for the user, without advancing `self` yet.
    ///
    /// On the first call, initializes `self` immediately and returns an empty
    /// [`Happened`] with `None` so events already waiting when Ruvi starts
    /// are not alerted.
    pub fn diff(
        &mut self,
        teams: &Teams,
        root: &Path,
        mut waits: Vec<Waits>,
    ) -> (Happened, Option<Snapshot>) {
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
        let Some(before) = &self.0 else {
            self.0 = Some(now);
            return (Happened::default(), None);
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
                    failed.push(Failed {
                        goal: goal.name.clone(),
                        team: teams.team_of(goal, Some(task)).map(str::to_owned),
                        task: task.id.clone(),
                        test: task.test.clone(),
                        before,
                        now,
                    });
                }
            }
        }
        let happened = Happened {
            waits,
            done: done.map(|goal| goal.name.clone()).collect(),
            failed,
        };
        (happened, Some(Snapshot(now)))
    }

    /// Commits a snapshot returned by [`Self::diff`] after `notice/list`
    /// succeeded or there was nothing to tell.
    pub fn commit(&mut self, snapshot: Snapshot) {
        self.0 = Some(snapshot.0);
    }
}

/// The first of `all`, and how many more there are, bounded to [`MAX_MESSAGE`].
fn message(all: &[String]) -> Option<String> {
    let first = one_line(all.first()?);
    Some(match all.len() {
        1 => cut_chars(&first, MAX_MESSAGE),
        many => {
            let more = format!(" (and {} more)", many - 1);
            let room = MAX_MESSAGE.saturating_sub(more.chars().count());
            format!("{}{more}", cut_chars(&first, room))
        }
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
            let texts: Vec<_> = reached.map(Failed::format).collect();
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
    ///
    /// Returns `true` when there was nothing to tell or `notice/list`
    /// succeeded, and `false` when `notice/list` failed so the caller can keep
    /// the prior [`Told`] watermark and retry on the next poll.
    pub async fn tell(&self, host: &Host, socket: &Daemon) -> bool {
        if self.is_empty() {
            return true;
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
                true
            }
            Err(problem) => {
                eprintln!("ruvi-harness: cannot tell what happened: {problem}");
                false
            }
        }
    }
}

#[cfg(test)]
#[path = "notices_tests.rs"]
mod tests;
