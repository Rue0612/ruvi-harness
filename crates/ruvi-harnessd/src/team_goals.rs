//! The goals that teams of agents work on (`docs/collective-design.md` §2
//! and §3, decision `0032`), kept in memory and in [`TeamFiles`], and how
//! `agent/list` tells them to the map.
//!
//! The words come from the plan the user approved and from test runs, so
//! they are data: hidden characters are made visible. The code of the
//! judging tests is never listed.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use collective::plan::Task;
use collective::team::areas::{AreaError, Areas, WantedArea, take_place};
use collective::team::{Closed, GoalState, TaskState, Team, TeamError, Why};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_activity::Changes;
use crate::chats::now;
use crate::hidden_chars::show_hidden;
use crate::team_areas::ProjectAreas;
use crate::team_files::TeamFiles;

/// How a goal's id starts.
const ID_PREFIX: &str = "goal-";
/// Why a goal over its own limit is paused.
const OVER_LIMIT: &str = "the goal reached its token limit";
/// Why a goal is paused when the daemon started again.
const STARTED_AGAIN: &str = "the harness started again";

/// What a goal starts with.
#[derive(Debug)]
pub struct NewGoal {
    /// The project.
    pub repo_root: PathBuf,
    /// The agent of the config that works on it.
    pub backend: String,
    /// The plan and who works on it.
    pub team: Team,
    /// Most tokens all its agents may spend.
    pub max_tokens: Option<u64>,
    /// The area the user put it in.
    pub area: Option<String>,
}

/// An area that a goal uses, and the goal's place on that area's map.
#[derive(Debug, Serialize, Deserialize)]
struct UsedArea {
    id: String,
    place: u32,
}

/// A goal with its team, as its file keeps it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Goal {
    /// The project.
    pub repo_root: PathBuf,
    /// The agent of the config that works on it.
    pub backend: String,
    /// The plan and who works on it.
    pub team: Team,
    max_tokens: Option<u64>,
    done_at: Option<u64>,
    stopped: bool,
    /// The areas it uses, the one the user chose first.
    #[serde(default)]
    areas: Vec<UsedArea>,
    /// Its place on the project's map, which shows it when it links areas.
    #[serde(default)]
    place: Option<u32>,
    /// The area of each task that has one.
    #[serde(default)]
    task_areas: BTreeMap<String, String>,
}

impl Goal {
    /// Whether nobody works on it any more, for good.
    #[must_use]
    pub const fn is_over(&self) -> bool {
        self.stopped || self.done_at.is_some()
    }

    /// Ends it. Its agents are closed by whoever calls this.
    pub fn stop(&mut self) {
        self.stopped = true;
    }

    /// The tasks that agents have, each with its agent.
    #[must_use]
    pub fn working(&self) -> Vec<(String, String)> {
        let tasks = self.team.plan().tasks.iter();
        let with_agent = tasks.filter_map(|task| {
            let agent = self.team.work(&task.id)?.agent()?;
            Some((task.id.clone(), agent.to_owned()))
        });
        with_agent.collect()
    }

    /// Whether agents work or may open by themselves.
    fn is_moving(&self) -> bool {
        self.team.paused().is_none() && !(self.team.ready().is_empty() && self.working().is_empty())
    }

    /// Counts tokens spent on `task`, and pauses when they are too many.
    pub fn spent(&mut self, task: &str, tokens: u64) {
        self.team.spent(task, tokens);
        self.check_limit();
    }

    fn check_limit(&mut self) {
        if self.max_tokens.is_some_and(|max| self.team.tokens() >= max) {
            self.team.pause(OVER_LIMIT);
        }
    }

    /// Opens agents again, with a new limit when there is one.
    pub fn go_on(&mut self, max_tokens: Option<u64>) {
        self.max_tokens = max_tokens.or(self.max_tokens);
        self.team.go_on();
        self.check_limit();
    }

    /// The user accepted `task`.
    ///
    /// # Errors
    ///
    /// When it does not wait for a review.
    pub fn accept(&mut self, task: &str) -> Result<(), TeamError> {
        self.team.accept(task)?;
        if self.team.goal_state() == GoalState::Done {
            self.done_at = Some(now());
        }
        Ok(())
    }

    fn to_json(&self, id: &str) -> Value {
        let tasks: Vec<Value> = self
            .team
            .plan()
            .tasks
            .iter()
            .zip(1..)
            .map(|(task, place)| self.task_json(task, place))
            .collect();
        let count = |state| {
            let tasks = self.team.plan().tasks.iter();
            tasks
                .filter(|t| self.team.state(&t.id) == Some(state))
                .count()
        };
        json!({
            "id": id,
            "name": show_hidden(&self.team.plan().goal),
            "repoRoot": self.repo_root,
            "state": if self.stopped { "stopped" } else { goal_state(self.team.goal_state()) },
            "paused": self.team.paused(),
            "done": count(TaskState::Done),
            "total": tasks.len(),
            "running": count(TaskState::Working),
            "tokens": self.team.tokens(),
            "maxTokens": self.max_tokens,
            "doneAt": self.done_at,
            "areas": self.areas,
            "place": self.place,
            "tasks": tasks,
        })
    }

    /// `place` is that of the task among those of its goal: a plan never
    /// changes, so its order is enough.
    fn task_json(&self, task: &Task, place: u32) -> Value {
        let work = self.team.work(&task.id);
        let closed = work.map(|work| work.closed().iter().map(closed_json).collect::<Vec<_>>());
        json!({
            "id": task.id,
            "goal": show_hidden(&task.goal),
            "state": self.team.state(&task.id).map(task_state),
            "after": task.after,
            "provides": task.provides,
            "needs": task.needs,
            "test": task.test.name,
            "area": self.task_areas.get(&task.id),
            "place": place,
            "agent": work.and_then(|work| work.agent().or_else(|| work.in_review())),
            "tries": work.map(collective::team::Work::tries),
            "tokens": work.map(collective::team::Work::tokens),
            "closed": closed,
        })
    }
}

const fn goal_state(state: GoalState) -> &'static str {
    match state {
        GoalState::Waiting => "waiting",
        GoalState::Running => "running",
        GoalState::Paused => "paused",
        GoalState::Done => "done",
    }
}

const fn task_state(state: TaskState) -> &'static str {
    match state {
        TaskState::Waiting => "waiting",
        TaskState::Next => "next",
        TaskState::Paused => "paused",
        TaskState::Working => "working",
        TaskState::NeedsReview => "needs_review",
        TaskState::Stuck => "stuck",
        TaskState::Done => "done",
    }
}

fn closed_json(closed: &Closed) -> Value {
    let (why, failure) = match &closed.why {
        Why::SameFailure(failure) => ("same_failure", Some(failure)),
        Why::Limit => ("limit", None),
        Why::Ended => ("ended", None),
        Why::Stopped => ("stopped", None),
        Why::Unsafe => ("unsafe", None),
    };
    json!({
        "agent": closed.agent,
        "why": why,
        "failure": failure.map(|f| json!({ "message": f.message, "at": f.at })),
    })
}

#[derive(Debug)]
struct Kept {
    /// How many goals there were.
    count: u64,
    goals: BTreeMap<String, Goal>,
    areas: ProjectAreas,
}

impl Kept {
    /// The goals on the maps of the project at `root`.
    fn goals_of(&self, root: &Path) -> impl Iterator<Item = &Goal> {
        let root = root.to_path_buf();
        self.goals.values().filter(move |g| g.repo_root == root)
    }

    /// Gives `goal` its areas and a free place on each map that shows it.
    fn place(&self, goal: &mut Goal, chosen: Option<&str>) -> Result<(), AreaError> {
        let areas = self.areas.of(&goal.repo_root);
        if chosen.is_some_and(|id| areas.get(id).is_none()) {
            return Err(AreaError::Unknown);
        }
        let chosen = chosen.map(str::to_owned);
        let mut used: Vec<String> = chosen.clone().into_iter().collect();
        for task in &goal.team.plan().tasks {
            let by_files = task.owns.iter().find_map(|item| areas.of(item.path()));
            let Some(area) = by_files.map(|a| a.id.clone()).or_else(|| chosen.clone()) else {
                continue;
            };
            if !used.contains(&area) {
                used.push(area.clone());
            }
            goal.task_areas.insert(task.id.clone(), area);
        }
        for id in used {
            let others = self.goals_of(&goal.repo_root).flat_map(|g| &g.areas);
            let mut taken = others.filter(|a| a.id == id).map(|a| a.place).collect();
            let place = take_place(&mut taken);
            goal.areas.push(UsedArea { id, place });
        }
        if goal.areas.len() > 1 {
            let mut taken: BTreeSet<u32> = areas.list().iter().map(|a| a.place).collect();
            taken.extend(self.goals_of(&goal.repo_root).filter_map(|g| g.place));
            goal.place = Some(take_place(&mut taken));
        }
        Ok(())
    }
}

/// Every goal that the user has not read as finished yet.
#[derive(Clone, Debug)]
pub struct Goals {
    kept: Arc<Mutex<Kept>>,
    files: TeamFiles,
    changes: Arc<Changes>,
}

impl Goals {
    /// No goals. What changes is told to `changes` and kept in `files`.
    #[must_use]
    pub fn new(changes: Arc<Changes>, files: TeamFiles, areas: ProjectAreas) -> Self {
        let kept = Kept {
            count: 0,
            goals: BTreeMap::new(),
            areas,
        };
        Self {
            kept: Arc::new(Mutex::new(kept)),
            files,
            changes,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the areas and the goals back from their files, once, before any is added.
    /// Those that would go on by themselves are paused: the user may not be
    /// there, and agents cost tokens. Returns their ids.
    ///
    /// # Errors
    ///
    /// When the files can't be read. One that is damaged only stays out.
    pub fn load(&self) -> io::Result<Vec<String>> {
        let mut kept = self.lock();
        kept.areas.load()?;
        self.files.tidy()?;
        for (id, goal) in self.files.load()? {
            let Some(number) = id.strip_prefix(ID_PREFIX).and_then(|n| n.parse().ok()) else {
                continue;
            };
            kept.count = kept.count.max(number);
            match goal {
                Ok(mut goal) => {
                    if goal.is_moving() {
                        goal.team.pause(STARTED_AGAIN);
                    }
                    kept.goals.insert(id, goal);
                }
                Err(err) => eprintln!("ruvi-harnessd: the team of `{id}` is not read: {err}"),
            }
        }
        Ok(kept.goals.keys().cloned().collect())
    }

    /// Deletes the goals that did not change for the days they are kept.
    ///
    /// # Errors
    ///
    /// When a file can't be deleted.
    pub fn tidy(&self) -> io::Result<()> {
        let mut kept = self.lock();
        let gone = self.files.tidy()?;
        kept.goals.retain(|id, _| !gone.contains(id));
        drop(kept);
        if !gone.is_empty() {
            self.changes.tell();
        }
        Ok(())
    }

    /// Keeps `goal` in its file, or deletes that of one the user stopped. A
    /// team goes on when its file can't be written.
    fn save(&self, id: &str, goal: &Goal) {
        let saved = if goal.stopped {
            self.files.delete(id)
        } else {
            self.files.save(id, goal)
        };
        if let Err(err) = saved {
            eprintln!("ruvi-harnessd: the team of `{id}` is not saved: {err}");
        }
    }

    /// The areas of the project at `root`.
    #[must_use]
    pub fn areas(&self, root: &Path) -> Areas {
        self.lock().areas.of(root)
    }

    /// Every area, for `agent/list`.
    #[must_use]
    pub fn list_areas(&self) -> Vec<Value> {
        self.lock().areas.list()
    }

    /// Makes the areas of the project at `root` like `wanted`. Goals keep
    /// the areas they started with, so one that has a goal can't go.
    ///
    /// # Errors
    ///
    /// Why they can't be like that, or can't be written.
    pub fn set_areas(&self, root: &Path, wanted: Vec<WantedArea>) -> Result<Areas, String> {
        let mut kept = self.lock();
        let used = kept.goals_of(root).flat_map(|g| &g.areas);
        let in_use: BTreeSet<String> = used.map(|area| area.id.clone()).collect();
        let taken = kept.goals_of(root).filter_map(|g| g.place).collect();
        let areas = kept.areas.of(root).changed(wanted, &in_use, taken);
        let areas = areas.map_err(|err| err.to_string())?;
        let set = kept.areas.set(root, areas.clone());
        set.map_err(|err| err.to_string())?;
        drop(kept);
        self.changes.tell();
        Ok(areas)
    }

    /// Keeps a goal, and returns its id.
    ///
    /// # Errors
    ///
    /// When the project has not the area it should go in.
    pub fn add(&self, new: NewGoal) -> Result<String, AreaError> {
        let mut kept = self.lock();
        let mut goal = Goal {
            repo_root: new.repo_root,
            backend: new.backend,
            team: new.team,
            max_tokens: new.max_tokens,
            done_at: None,
            stopped: false,
            areas: Vec::new(),
            place: None,
            task_areas: BTreeMap::new(),
        };
        kept.place(&mut goal, new.area.as_deref())?;
        kept.count += 1;
        let id = format!("{ID_PREFIX}{}", kept.count);
        self.save(&id, &goal);
        kept.goals.insert(id.clone(), goal);
        drop(kept);
        self.changes.tell();
        Ok(id)
    }

    /// What `look` says of goal `id`, when there is one.
    pub fn look<T>(&self, id: &str, look: impl FnOnce(&Goal) -> T) -> Option<T> {
        self.lock().goals.get(id).map(look)
    }

    /// Whether `agent` of `root` does a task of a goal.
    #[must_use]
    pub fn have_agent(&self, root: &Path, agent: &str) -> bool {
        let kept = self.lock();
        let mut goals = kept.goals_of(root);
        goals.any(|goal| goal.working().iter().any(|(_, at_work)| at_work == agent))
    }

    /// Changes goal `id`, when there is one, and tells it.
    pub fn change<T>(&self, id: &str, change: impl FnOnce(&mut Goal) -> T) -> Option<T> {
        // Saved under the lock, so an older state never comes last.
        let changed = self.lock().goals.get_mut(id).map(|goal| {
            let changed = change(goal);
            self.save(id, goal);
            changed
        });
        if changed.is_some() {
            self.changes.tell();
        }
        changed
    }

    /// The user read that goal `id`, or every goal, is over: it goes. One
    /// that still runs stays. Returns those that went.
    pub fn read(&self, id: Option<&str>) -> Vec<String> {
        let mut kept = self.lock();
        let read = |(its, goal): (&String, &Goal)| {
            (goal.is_over() && id.is_none_or(|id| id == its)).then(|| its.clone())
        };
        let gone: Vec<String> = kept.goals.iter().filter_map(read).collect();
        kept.goals.retain(|id, _| !gone.contains(id));
        for id in &gone {
            if let Err(err) = self.files.delete(id) {
                eprintln!("ruvi-harnessd: the team of `{id}` is not deleted: {err}");
            }
        }
        drop(kept);
        if !gone.is_empty() {
            self.changes.tell();
        }
        gone
    }

    /// Every goal, for `agent/list`.
    #[must_use]
    pub fn list(&self) -> Vec<Value> {
        let kept = self.lock();
        kept.goals
            .iter()
            .map(|(id, goal)| goal.to_json(id))
            .collect()
    }
}

#[cfg(test)]
#[path = "team_goals_tests.rs"]
mod tests;
