//! The goals that teams of agents work on, in memory
//! (`docs/collective-design.md` §2 and §3, decision `0032`), and how
//! `agent/list` tells them to the map.
//!
//! The words come from the plan the user approved and from test runs, so
//! they are data: hidden characters are made visible. The code of the
//! judging tests is never listed.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use collective::plan::Task;
use collective::team::{Closed, GoalState, TaskState, Team, TeamError, Why};
use serde_json::{Value, json};

use crate::agent_activity::Changes;
use crate::chats::now;
use crate::hidden_chars::show_hidden;

/// How a goal's id starts.
const ID_PREFIX: &str = "goal-";
/// Why a goal over its own limit is paused.
const OVER_LIMIT: &str = "the goal reached its token limit";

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
}

/// A goal with its team.
#[derive(Debug)]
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
            .map(|task| self.task_json(task))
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
            "tasks": tasks,
        })
    }

    fn task_json(&self, task: &Task) -> Value {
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

#[derive(Debug, Default)]
struct Kept {
    /// How many goals there were.
    count: u64,
    goals: BTreeMap<String, Goal>,
}

/// Every goal that the user has not read as finished yet.
#[derive(Clone, Debug)]
pub struct Goals {
    kept: Arc<Mutex<Kept>>,
    changes: Arc<Changes>,
}

impl Goals {
    /// No goals. What changes is told to `changes`.
    #[must_use]
    pub fn new(changes: Arc<Changes>) -> Self {
        Self {
            kept: Arc::default(),
            changes,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps a goal, and returns its id.
    pub fn add(&self, new: NewGoal) -> String {
        let mut kept = self.lock();
        kept.count += 1;
        let id = format!("{ID_PREFIX}{}", kept.count);
        let goal = Goal {
            repo_root: new.repo_root,
            backend: new.backend,
            team: new.team,
            max_tokens: new.max_tokens,
            done_at: None,
            stopped: false,
        };
        kept.goals.insert(id.clone(), goal);
        drop(kept);
        self.changes.tell();
        id
    }

    /// What `look` says of goal `id`, when there is one.
    pub fn look<T>(&self, id: &str, look: impl FnOnce(&Goal) -> T) -> Option<T> {
        self.lock().goals.get(id).map(look)
    }

    /// Changes goal `id`, when there is one, and tells it.
    pub fn change<T>(&self, id: &str, change: impl FnOnce(&mut Goal) -> T) -> Option<T> {
        let changed = self.lock().goals.get_mut(id).map(change);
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
