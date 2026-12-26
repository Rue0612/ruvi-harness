//! The teams and their goals, as the daemon's `agent/list` tells them
//! (harness decisions `0034` and `0038`).

use std::collections::HashSet;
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
    /// Its agent wants to do something that needs the user's yes.
    NeedsYes,
    /// It passed alone, and is tested with the tasks it depends on.
    Joining,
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
    /// What only a draft has.
    #[serde(flatten)]
    pub draft: Option<Draft>,
    /// Whether the user read the page of the whole plan.
    #[serde(skip)]
    pub read: bool,
}

/// What `agent/list` tells of a plan that waits for the user.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    /// The agent that wrote it.
    pub by: String,
    /// Of its text: an answer to it names this.
    pub hash: String,
    /// Of the page of the whole plan.
    pub page_hash: String,
    #[serde(default)]
    pub can_undo: bool,
    /// The tasks that its last change took away.
    #[serde(default)]
    pub gone: Vec<Gone>,
}

/// A task that is not in the plan any more.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Gone {
    pub id: String,
    /// The number it had on the goal's map.
    pub place: Option<u32>,
    /// The task that has its code now.
    pub into: Option<String>,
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
    /// The calls of its agent that wait for the user's yes.
    #[serde(default)]
    pub asks: Option<Vec<Ask>>,
    /// The works of other goals that fail with its own.
    #[serde(default)]
    pub clashes: Vec<Clash>,
    /// Of its page, in a draft.
    #[serde(default)]
    pub hash: Option<String>,
    /// In a draft: not as it was before the last change.
    #[serde(default)]
    pub changed: bool,
    /// Whether the user read its page.
    #[serde(skip)]
    pub read: bool,
}

/// A call that an agent makes only with the user's yes.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Ask {
    pub tool: String,
}

/// A work of another goal that passes alone, as this task's does, and fails
/// with it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Clash {
    /// The id of that goal.
    pub goal: String,
    /// What it is called.
    pub name: String,
    pub why: String,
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

    /// The calls that wait for the user's yes.
    pub fn asks(&self) -> &[Ask] {
        self.asks.as_deref().unwrap_or_default()
    }

    /// Whether it waits for the user.
    pub const fn needs_user(&self) -> bool {
        matches!(
            self.state,
            TaskState::NeedsYes | TaskState::NeedsReview | TaskState::Stuck
        )
    }
}

impl Teams {
    /// Marks the pages whose hash is in `read`.
    pub fn mark(&mut self, read: &HashSet<String>) {
        for goal in &mut self.goals {
            let Some(draft) = &goal.draft else {
                continue;
            };
            goal.read = read.contains(&draft.page_hash);
            for task in &mut goal.tasks {
                task.read = task.hash.as_ref().is_some_and(|hash| read.contains(hash));
            }
        }
    }
}

impl Goal {
    /// How many pages of its plan the user did not read.
    pub fn unread(&self) -> usize {
        let tasks = self.tasks.iter().filter(|task| !task.read).count();
        tasks + usize::from(!self.read)
    }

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
