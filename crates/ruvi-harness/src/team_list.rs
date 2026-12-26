//! The teams and their goals, as the daemon's `agent/list` tells them
//! (harness decisions `0034` and `0038`).

use std::path::PathBuf;

use serde::Deserialize;

/// What an answer without teams, or from an older daemon, has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Teams {
    pub areas: Vec<Area>,
    pub goals: Vec<Goal>,
}

/// A permanent team of a project. On the screen it is a "team".
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Area {
    pub repo_root: PathBuf,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub paths: Vec<String>,
    /// Its number on the project's map.
    pub place: u32,
}

/// Where a goal is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalState {
    /// A plan that waits for the user's yes.
    Draft,
    Waiting,
    Running,
    Paused,
    Stopped,
    Done,
    /// One that a newer daemon knows.
    #[serde(other)]
    Other,
}

/// Where a task is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Draft,
    Waiting,
    Next,
    Paused,
    Working,
    NeedsReview,
    Stuck,
    Done,
    /// One that a newer daemon knows.
    #[serde(other)]
    Other,
}

/// A team that works on a goal, and the goal's number on that team's map.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct InArea {
    pub id: String,
    pub place: u32,
}

/// One goal, with its tasks in the order of the plan.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Goal {
    pub id: String,
    pub name: String,
    pub repo_root: PathBuf,
    pub state: GoalState,
    /// Why no new agent opens.
    #[serde(default)]
    pub paused: Option<String>,
    pub done: usize,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub max_tokens: Option<u64>,
    #[serde(default)]
    pub areas: Vec<InArea>,
    /// Its number on the project's map, when that shows it.
    #[serde(default)]
    pub place: Option<u32>,
    pub tasks: Vec<Task>,
}

/// One task of a goal, which one agent does.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub goal: String,
    pub state: TaskState,
    #[serde(default)]
    pub owns: Vec<String>,
    #[serde(default)]
    pub after: Vec<String>,
    #[serde(default)]
    pub provides: Vec<String>,
    #[serde(default)]
    pub needs: Vec<String>,
    /// The name of the test that judges it.
    #[serde(default)]
    pub test: String,
    #[serde(default)]
    pub area: Option<String>,
    /// Its number on the goal's map.
    #[serde(default)]
    pub place: Option<u32>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub tokens: Option<u64>,
    /// The agents that gave up on it.
    #[serde(default)]
    pub closed: Option<Vec<Closed>>,
}

/// An agent that a task had.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Closed {
    pub agent: String,
    pub why: String,
}

impl Task {
    /// The agents that gave up on it.
    pub fn closed(&self) -> &[Closed] {
        self.closed.as_deref().unwrap_or_default()
    }

    /// Whether it waits for the user.
    pub const fn needs_user(&self) -> bool {
        matches!(self.state, TaskState::NeedsReview | TaskState::Stuck)
    }
}

impl Goal {
    /// The number of things in it that wait for the user. A draft waits for
    /// one yes.
    pub fn needs(&self) -> usize {
        match self.state {
            GoalState::Draft => 1,
            _ => self.tasks.iter().filter(|t| t.needs_user()).count(),
        }
    }

    /// Whether nobody works on it any more, for good.
    pub const fn is_over(&self) -> bool {
        matches!(self.state, GoalState::Done | GoalState::Stopped)
    }

    /// The tasks an agent works on now.
    pub fn working(&self) -> impl Iterator<Item = &Task> {
        let working = |t: &&Task| t.state == TaskState::Working;
        self.tasks.iter().filter(working)
    }
}

/// Whether `goal` is on the map of the team `area`.
pub fn uses(goal: &Goal, area: &str) -> bool {
    goal.areas.iter().any(|used| used.id == area)
}

/// Those of `goals` on the map of the team `area`.
pub fn in_area<'a>(goals: &[&'a Goal], area: &str) -> Vec<&'a Goal> {
    let goals = goals.iter().copied();
    goals.filter(|goal| uses(goal, area)).collect()
}
