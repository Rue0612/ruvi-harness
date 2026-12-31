//! What the daemon says of the agents that the project's chat opened (harness
//! decision `0117`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::project_chat::opened::PLAN_LINE;
use ruvi_plugin_sdk::protocol::{ChatTask, ChatTaskState};
use serde::Deserialize;

use crate::team_list::{Ask, Goal, GoalState};

/// What `<CR>` does on the line of an agent.
const OPEN_REVIEW: &str = "open the review";
const OPEN_CHAT: &str = "open its chat";
/// Shown for an agent whose chat is gone.
const DELETED: &str = "chat deleted";
/// Shown for what waits for the user.
const NEEDS_YOU: &str = "needs you";

/// How the line of a plan calls it, and what `<CR>` does there.
const PLAN: &str = "plan";
const READ_PLAN: &str = "read the plan";
const DECIDE: &str = "decide what to do";
const SHOW_CARD: &str = "show it on the map";
/// Shown for a plan that the user refused, or took off the map.
const NO_PLAN: &str = "not on the map any more";

/// Whether `id` is of the line of a plan.
pub fn is_plan(id: &str) -> bool {
    id.starts_with(PLAN_LINE)
}

/// What the line of the plan of `goal` says.
fn plan_task(goal: &Goal) -> ChatTask {
    let (state, note, open) = match goal.state {
        GoalState::Draft => (ChatTaskState::Waiting, NEEDS_YOU, READ_PLAN),
        GoalState::Done => (ChatTaskState::Done, "finished", SHOW_CARD),
        GoalState::Stopped => (ChatTaskState::Stopped, "stopped", SHOW_CARD),
        _ if goal.needs() > 0 => (ChatTaskState::Waiting, NEEDS_YOU, DECIDE),
        GoalState::Paused => (ChatTaskState::Stopped, "paused", SHOW_CARD),
        _ => (ChatTaskState::Working, "working", SHOW_CARD),
    };
    ChatTask {
        state,
        name: PLAN.to_owned(),
        note: note.to_owned(),
        open: open.to_owned(),
    }
}

/// How such an agent is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenedState {
    /// Its turn runs.
    Working,
    /// It asks the user.
    Waiting,
    /// Its turn ended as it should.
    Done,
    /// An error or a limit ended it.
    Failed,
    /// The user stopped it, or it was cut short.
    Stopped,
}

/// One of those agents, in `agent/list`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenedAgent {
    pub id: String,
    pub repo_root: PathBuf,
    pub state: OpenedState,
    /// The files it changed that wait for the user's review.
    pub files: usize,
    /// The calls that wait for the user's yes (decision `0118`).
    #[serde(default)]
    pub asks: Vec<Ask>,
}

impl OpenedAgent {
    const fn has_ended(&self) -> bool {
        !matches!(self.state, OpenedState::Working | OpenedState::Waiting)
    }

    const fn has_review(&self) -> bool {
        matches!(self.state, OpenedState::Done) && self.files > 0
    }

    fn task(&self) -> ChatTask {
        let (state, note) = match self.state {
            OpenedState::Working => (ChatTaskState::Working, "working"),
            OpenedState::Waiting => (ChatTaskState::Waiting, NEEDS_YOU),
            OpenedState::Done if self.files > 0 => (ChatTaskState::Done, "review ready"),
            OpenedState::Done => (ChatTaskState::Done, "finished"),
            OpenedState::Failed => (ChatTaskState::Failed, "failed"),
            OpenedState::Stopped => (ChatTaskState::Stopped, "stopped"),
        };
        let open = if self.has_review() {
            OPEN_REVIEW
        } else {
            OPEN_CHAT
        };
        ChatTask {
            state,
            name: self.id.clone(),
            note: note.to_owned(),
            open: open.to_owned(),
        }
    }
}

/// What the daemon said last.
#[derive(Debug, Default)]
struct Known {
    /// `None` until it said something.
    agents: Option<Vec<OpenedAgent>>,
    /// The goals of teams, some of which such a chat planned.
    goals: Vec<Goal>,
    /// The projects whose chat answered although the user wrote nothing.
    woken: Vec<PathBuf>,
}

/// All of them, and the plans of those chats (decision `0139`).
#[derive(Clone, Debug, Default)]
pub struct OpenedAgents(Arc<Mutex<Known>>);

impl OpenedAgents {
    fn lock(&self) -> MutexGuard<'_, Known> {
        // A panic while holding the lock leaves the lists usable.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set(&self, agents: Vec<OpenedAgent>) {
        self.lock().agents = Some(agents);
    }

    /// The goals of teams, and the projects whose chat was `woken`.
    pub fn set_plans(&self, goals: Vec<Goal>, woken: Vec<PathBuf>) {
        let mut known = self.lock();
        (known.goals, known.woken) = (goals, woken);
    }

    /// Those of the project at `root`.
    pub fn of(&self, root: &Path) -> OpenedHere {
        OpenedHere {
            root: root.canonicalize().unwrap_or_else(|_| root.to_owned()),
            all: self.clone(),
        }
    }
}

/// Those of one project.
#[derive(Clone, Debug, Default)]
pub struct OpenedHere {
    root: PathBuf,
    all: OpenedAgents,
}

impl OpenedHere {
    fn find(&self, id: &str) -> Option<OpenedAgent> {
        let known = self.all.lock();
        let mut agents = known.agents.iter().flatten();
        let agent = agents.find(|agent| agent.id == id && agent.repo_root == self.root);
        agent.cloned()
    }

    /// The goal of the plan whose line has `id`.
    pub fn plan(&self, id: &str) -> Option<Goal> {
        let id = id.strip_prefix(PLAN_LINE)?;
        let known = self.all.lock();
        let mut goals = known.goals.iter();
        let goal = goals.find(|goal| goal.id == id && goal.repo_root == self.root);
        goal.cloned()
    }

    /// Whether the project's chat has an answer to no message of the user,
    /// which no Ruvi showed yet.
    pub fn is_woken(&self) -> bool {
        self.all.lock().woken.contains(&self.root)
    }

    /// All of them.
    pub fn agents(&self) -> Vec<OpenedAgent> {
        let known = self.all.lock();
        let here = known.agents.iter().flatten();
        let here = here.filter(|agent| agent.repo_root == self.root);
        here.cloned().collect()
    }

    /// Whether `id` waits for the user's yes.
    pub fn is_waiting(&self, id: &str) -> bool {
        let waiting = |agent: OpenedAgent| agent.state == OpenedState::Waiting;
        self.find(id).is_some_and(waiting)
    }

    /// The call of `id` that waits for the user first.
    pub fn asks_first(&self, id: &str) -> Option<Ask> {
        self.find(id)?.asks.into_iter().next()
    }

    /// Whether `id` works now.
    pub fn is_working(&self, id: &str) -> bool {
        let working = |agent: OpenedAgent| agent.state == OpenedState::Working;
        self.find(id).is_some_and(working)
    }

    /// Whether `id` is one of them.
    pub fn has(&self, id: &str) -> bool {
        self.find(id).is_some()
    }

    /// Whether the turn of `id` ended, or all the work of that plan.
    pub fn has_ended(&self, id: &str) -> bool {
        if is_plan(id) {
            return self.plan(id).is_some_and(|goal| goal.is_over());
        }
        self.find(id).is_some_and(|agent| agent.has_ended())
    }

    /// Whether the work of `id` waits for the user's review.
    pub fn has_review(&self, id: &str) -> bool {
        self.find(id).is_some_and(|agent| agent.has_review())
    }

    /// What the line about the end of `id` says: as the other one, and how
    /// many files wait for the review.
    pub fn end(&self, id: &str) -> ChatTask {
        let mut task = self.task(id);
        if let Some(agent) = self.find(id).filter(OpenedAgent::has_review) {
            let many = agent.files;
            let files = if many == 1 { "file" } else { "files" };
            task.note = format!("finished · {many} {files}");
        }
        task
    }

    /// What the line of `id` says.
    pub fn task(&self, id: &str) -> ChatTask {
        if let Some(agent) = self.find(id) {
            return agent.task();
        }
        if let Some(goal) = self.plan(id) {
            return plan_task(&goal);
        }
        let is_known = self.all.lock().agents.is_some();
        let (name, gone) = if is_plan(id) {
            (PLAN, NO_PLAN)
        } else {
            (id, DELETED)
        };
        ChatTask {
            state: ChatTaskState::Stopped,
            name: name.to_owned(),
            note: if is_known { gone } else { "" }.to_owned(),
            open: String::new(),
        }
    }
}

#[cfg(test)]
#[path = "chat_opened_tests.rs"]
mod tests;
