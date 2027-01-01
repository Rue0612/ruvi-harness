//! The teams and their goals, as the daemon's `agent/list` tells them
//! (harness decisions `0034` and `0038`).

use std::collections::HashSet;
use std::path::PathBuf;

use ruvi_harnessd::Partner;
use ruvi_harnessd::allowed::request_tool::TOOL_REQUEST_ACCESS;
use serde::Deserialize;

use crate::ai_plan::AiPlan;
use crate::outcome::Agent;

/// What an answer without teams, or from an older daemon, has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Teams {
    pub areas: Vec<Area>,
    pub goals: Vec<Goal>,
    /// The plans of AIs that ran out, of teams and of single agents.
    pub plans: Vec<AiPlan>,
    /// What agents asked access for, of teams and of any other chat.
    pub access: Vec<Access>,
}

/// An agent asked for a command, in words that only the user reads (decision
/// `0102`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Access {
    /// The agent's id.
    pub id: String,
    pub repo_root: PathBuf,
    /// The user's answer names it.
    pub request: String,
    /// Its words. Empty when it asks about `command`.
    pub why: String,
    /// The command that the user allowed and that stopped, since a file of it
    /// changed (decision `0112`).
    #[serde(default)]
    pub command: Option<String>,
    /// The task it is for, in a team.
    #[serde(default)]
    pub task: Option<String>,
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
    /// Whether that was picked for it, not just the lowest free one.
    #[serde(default)]
    pub chosen: bool,
    /// The other project, when the team works on two (decision `0153`).
    #[serde(default)]
    pub with: Option<Partner>,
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
    /// The user wants the goal without it.
    LeftOut,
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
    /// The id of the task of the project's plan that it does.
    #[serde(default)]
    pub plan_task: Option<String>,
    /// Its number on the project's map, when that shows it.
    #[serde(default)]
    pub place: Option<u32>,
    #[serde(default)]
    pub chosen: bool,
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
    /// Whether the user paused it alone, also while its turn ends.
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub tokens: Option<u64>,
    /// How many times its test failed, with all its agents.
    #[serde(default)]
    pub failed: Option<usize>,
    /// The agents that gave up on it.
    #[serde(default)]
    pub closed: Option<Vec<Closed>>,
    /// While it is stuck: the tasks that can't be done without it.
    #[serde(default)]
    pub built_on: Vec<String>,
    /// The calls of its agent that wait for the user's yes.
    #[serde(default)]
    pub asks: Option<Vec<Ask>>,
    /// The works of other goals that fail with its own.
    #[serde(default)]
    pub clashes: Vec<Clash>,
    /// The goals whose turn comes before its own.
    #[serde(default)]
    pub waits_for: Vec<OtherGoal>,
    /// While it is stuck: names another text of it that waits for the user's
    /// yes (decision `0139`).
    #[serde(default)]
    pub fix: Option<String>,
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Ask {
    pub tool: String,
    #[serde(default)]
    pub summary: String,
    /// All that the call has.
    #[serde(default)]
    pub input: String,
    /// What the agent wrote right before it (decision `0131`). Empty when it
    /// wrote nothing. It is only the agent's word.
    #[serde(default)]
    pub reason: String,
    /// The user's answer names it.
    #[serde(default)]
    pub hash: String,
}

impl Ask {
    /// Whether it asks for access, which [`Teams::access`] has too.
    pub fn is_access(&self) -> bool {
        self.tool == TOOL_REQUEST_ACCESS
    }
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

/// Another goal, as the card of a task names it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct OtherGoal {
    /// What it is called.
    pub name: String,
}

/// An agent that a task had.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Closed {
    pub agent: String,
    pub why: String,
    /// What it spent.
    #[serde(default)]
    pub tokens: Option<u64>,
}

impl Task {
    /// The agents that gave up on it.
    pub fn closed(&self) -> &[Closed] {
        self.closed.as_deref().unwrap_or_default()
    }

    /// Whether the user stopped its last agent, so that none gave up.
    pub fn is_stopped(&self) -> bool {
        self.closed()
            .last()
            .is_some_and(|last| last.why == "stopped")
    }

    /// The calls that wait for the user's yes.
    pub fn asks(&self) -> &[Ask] {
        self.asks.as_deref().unwrap_or_default()
    }

    /// Whether someone works on it, or it waits for the user: it has a card.
    pub const fn is_active(&self) -> bool {
        let at_work = matches!(self.state, TaskState::Working | TaskState::Joining);
        let held = matches!(
            self.state,
            TaskState::Paused | TaskState::Next | TaskState::Other
        );
        // A pause of the user's own needs a card to go on from.
        self.needs_user() || at_work || self.paused || (held && self.agent.is_some())
    }

    /// Whether it has not started.
    pub const fn is_next(&self) -> bool {
        let waits = matches!(
            self.state,
            TaskState::Waiting | TaskState::Next | TaskState::Paused
        );
        waits && !self.is_active()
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
    /// The task that `agent` has, or gave up on.
    pub fn task_of(&self, (root, id): &Agent) -> Option<(&Goal, &Task)> {
        let has = |task: &&Task| {
            task.agent.as_ref() == Some(id) || task.closed().iter().any(|c| c.agent == *id)
        };
        let mut goals = self.goals.iter().filter(|goal| goal.repo_root == *root);
        goals.find_map(|goal| Some((goal, goal.tasks.iter().find(has)?)))
    }

    /// The name of the team that does `task` of `goal`, or all of `goal`.
    pub fn team_of(&self, goal: &Goal, task: Option<&Task>) -> Option<&str> {
        let its = task.and_then(|task| task.area.as_ref());
        let only = goal.areas.first().filter(|_| goal.areas.len() == 1);
        let id = its.or_else(|| only.map(|area| &area.id))?;
        let mut areas = self.areas.iter();
        let area = areas.find(|area| area.repo_root == goal.repo_root && area.id == *id);
        area.map(|area| area.name.as_str())
    }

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

    /// How many tasks it has, without those that the user left out.
    pub fn total(&self) -> usize {
        let is_in = |task: &&Task| task.state != TaskState::LeftOut;
        self.tasks.iter().filter(is_in).count()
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

/// What a card of a team is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnTeam {
    /// The project.
    pub root: PathBuf,
    /// The goal's id.
    pub goal: String,
    /// What the goal is called.
    pub name: String,
    /// The task, on the card of an agent.
    pub task: Option<Task>,
    /// What an answer to its plan names, while that waits for one.
    pub draft: Option<Draft>,
    /// How many pages of the plan the user did not read.
    pub unread: usize,
}

impl OnTeam {
    pub fn of(goal: &Goal, task: Option<&Task>) -> Self {
        Self {
            root: goal.repo_root.clone(),
            goal: goal.id.clone(),
            name: goal.name.clone(),
            task: task.cloned(),
            draft: goal.draft.clone(),
            unread: goal.unread(),
        }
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
