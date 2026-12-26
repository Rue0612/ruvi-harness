//! Who works on what in a team (`docs/collective-design.md` §3, decision
//! `0032`): which task of an approved [`Plan`] starts next, when an agent
//! counts as stuck, and when the user has to decide.
//!
//! Pure data and functions, with no I/O. Whoever runs the agents tells a
//! [`Team`] what happened and does what it answers. News comes from other
//! threads and may be late, so it names its agent: news of one that no
//! longer has the task is refused.

pub mod areas;
mod brief;
mod saved;
mod start_map;
mod work;

#[cfg(test)]
mod areas_tests;
#[cfg(test)]
mod brief_tests;
#[cfg(test)]
mod saved_tests;
#[cfg(test)]
mod start_map_tests;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::plan::{Plan, Problem, Task};

pub use self::brief::{brief, try_again};
use self::saved::SavedTeam;
pub use self::start_map::{START_MAP_BYTES, start_map};
pub use self::work::{Closed, Failure, Why, Work};
use self::work::{MAX_SAME_FAILURES, Stage};

/// Where a task is, as the map shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    /// Tasks before it are not accepted yet.
    Waiting,
    /// It starts as soon as an agent may open.
    Next,
    /// It could start, but the team is paused.
    Paused,
    /// Its agent works on it.
    Working,
    /// Its test passes, and the user has not accepted it yet.
    NeedsReview,
    /// Its agents gave up, and the user decides.
    Stuck,
    /// The user accepted it.
    Done,
}

/// Where the whole goal is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalState {
    /// No agent works: it waits for the user or for a free agent.
    Waiting,
    /// Some agent works.
    Running,
    /// No new agent opens until the user goes on.
    Paused,
    /// Every task is accepted.
    Done,
}

/// What happens to a task that its agent could not finish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterFailure {
    /// The same agent tries again.
    TryAgain,
    /// The agent closes, and the task waits for a new one.
    NewAgent,
    /// The agent closes, and the user decides.
    Stuck,
}

/// Why the team refuses something.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TeamError {
    /// No such task.
    #[error("the plan has no such task")]
    Unknown,
    /// The task cannot start now.
    #[error("the task is not ready to start")]
    NotReady,
    /// The task is not with that agent.
    #[error("the task is not with that agent")]
    NotItsAgent,
    /// The task does not wait for a review.
    #[error("the task is not waiting for a review")]
    NotInReview,
    /// The task does not wait for the user's decision.
    #[error("the task is not stuck")]
    NotStuck,
}

/// A plan that runs. Reading a saved one checks it again.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "SavedTeam")]
pub struct Team {
    plan: Plan,
    work: BTreeMap<String, Work>,
    paused: Option<String>,
}

impl Team {
    /// A team for `plan`, with no agent yet.
    ///
    /// # Errors
    ///
    /// What is wrong with the plan.
    pub fn new(plan: Plan) -> Result<Self, Vec<Problem>> {
        let problems = plan.check();
        if !problems.is_empty() {
            return Err(problems);
        }
        let ids = plan.tasks.iter().map(|task| task.id.clone());
        Ok(Self {
            work: ids.map(|id| (id, Work::default())).collect(),
            plan,
            paused: None,
        })
    }

    /// The plan it runs.
    #[must_use]
    pub const fn plan(&self) -> &Plan {
        &self.plan
    }

    /// What happened to `task`.
    #[must_use]
    pub fn work(&self, task: &str) -> Option<&Work> {
        self.work.get(task)
    }

    /// Where `task` is.
    #[must_use]
    pub fn state(&self, task: &str) -> Option<TaskState> {
        let work = self.work.get(task)?;
        Some(match work.stage {
            Stage::Open if !self.may_start(task) => TaskState::Waiting,
            Stage::Open if self.paused.is_some() => TaskState::Paused,
            Stage::Open => TaskState::Next,
            Stage::Working { .. } => TaskState::Working,
            Stage::Review { .. } => TaskState::NeedsReview,
            Stage::Stuck => TaskState::Stuck,
            Stage::Done => TaskState::Done,
        })
    }

    /// Whether every task before `task` is accepted.
    fn may_start(&self, task: &str) -> bool {
        let find = |id: &str| self.plan.tasks.iter().find(|task| task.id == id);
        let done = |id: &String| self.work.get(id).is_some_and(Work::is_done);
        find(task).is_some_and(|task| task.after.iter().all(done))
    }

    /// The tasks an agent may open for now, in the plan's order.
    #[must_use]
    pub fn ready(&self) -> Vec<&str> {
        let ids = self.plan.tasks.iter().map(|task: &Task| task.id.as_str());
        ids.filter(|id| self.state(id) == Some(TaskState::Next))
            .collect()
    }

    /// Where the goal is.
    #[must_use]
    pub fn goal_state(&self) -> GoalState {
        let mut works = self.work.values();
        if works.clone().all(Work::is_done) {
            GoalState::Done
        } else if self.paused.is_some() {
            GoalState::Paused
        } else if works.any(|work| work.agent().is_some()) {
            GoalState::Running
        } else {
            GoalState::Waiting
        }
    }

    /// The tokens of every agent the team had.
    #[must_use]
    pub fn tokens(&self) -> u64 {
        let tokens = self.work.values().map(Work::tokens);
        tokens.fold(0, u64::saturating_add)
    }

    /// Counts tokens spent on `task`.
    pub fn spent(&mut self, task: &str, tokens: u64) {
        if let Some(work) = self.work.get_mut(task) {
            work.tokens = work.tokens.saturating_add(tokens);
        }
    }

    /// Why no agent opens, when the team is paused.
    #[must_use]
    pub fn paused(&self) -> Option<&str> {
        self.paused.as_deref()
    }

    /// Opens no more agents. A turn that runs ends first.
    pub fn pause(&mut self, why: &str) {
        self.paused = Some(why.to_owned());
    }

    /// Opens agents again.
    pub fn go_on(&mut self) {
        self.paused = None;
    }

    fn work_mut(&mut self, task: &str) -> Result<&mut Work, TeamError> {
        self.work.get_mut(task).ok_or(TeamError::Unknown)
    }

    /// Gives `task` to `agent`, which just opened.
    ///
    /// # Errors
    ///
    /// When the task is not [`ready`](Self::ready).
    pub fn start(&mut self, task: &str, agent: &str) -> Result<(), TeamError> {
        match self.state(task) {
            None => Err(TeamError::Unknown),
            Some(TaskState::Next) => {
                self.work_mut(task)?.give(agent);
                Ok(())
            }
            Some(_) => Err(TeamError::NotReady),
        }
    }

    /// The test of `task` failed after `agent` said it was done.
    ///
    /// # Errors
    ///
    /// When the task is not with that agent.
    pub fn failed(
        &mut self,
        task: &str,
        agent: &str,
        failure: Failure,
    ) -> Result<AfterFailure, TeamError> {
        let work = self.work_mut(task)?;
        let failures = work.failures_of(agent)?;
        failures.push(failure.clone());
        let same = failures.iter().filter(|f| f.is_like(&failure)).count();
        if same < MAX_SAME_FAILURES {
            return Ok(AfterFailure::TryAgain);
        }
        work.close(agent, Why::SameFailure(failure))
    }

    /// `agent` closes without finishing `task`.
    ///
    /// # Errors
    ///
    /// When the task is not with that agent.
    pub fn close(&mut self, task: &str, agent: &str, why: Why) -> Result<AfterFailure, TeamError> {
        self.work_mut(task)?.close(agent, why)
    }

    /// `agent` is gone with its memory, and it is not its fault: the task
    /// waits for a new one, which does not count as one more.
    ///
    /// # Errors
    ///
    /// When the task is not with that agent.
    pub fn lost(&mut self, task: &str, agent: &str) -> Result<(), TeamError> {
        let work = self.work_mut(task)?;
        work.failures_of(agent)?;
        work.stage = Stage::Open;
        Ok(())
    }

    /// The test of `task` passes: the user reviews what `agent` did.
    ///
    /// # Errors
    ///
    /// When the task is not with that agent.
    pub fn passed(&mut self, task: &str, agent: &str) -> Result<(), TeamError> {
        let work = self.work_mut(task)?;
        work.failures_of(agent)?;
        work.stage = Stage::Review {
            agent: agent.to_owned(),
        };
        Ok(())
    }

    /// The user accepted `task`.
    ///
    /// # Errors
    ///
    /// When it does not wait for a review.
    pub fn accept(&mut self, task: &str) -> Result<(), TeamError> {
        let work = self.work_mut(task)?;
        let Stage::Review { .. } = work.stage else {
            return Err(TeamError::NotInReview);
        };
        work.stage = Stage::Done;
        Ok(())
    }

    /// The user asked for changes in `task`: the agent that did it comes
    /// back, with no tries. Returns that agent.
    ///
    /// # Errors
    ///
    /// When it does not wait for a review.
    pub fn answer_review(&mut self, task: &str) -> Result<&str, TeamError> {
        let work = self.work_mut(task)?;
        let Stage::Review { agent } = &work.stage else {
            return Err(TeamError::NotInReview);
        };
        let agent = agent.clone();
        work.give(&agent);
        work.agent().ok_or(TeamError::NotItsAgent)
    }

    /// The user wants one more agent on `task`.
    ///
    /// # Errors
    ///
    /// When it is not stuck.
    pub fn retry(&mut self, task: &str) -> Result<(), TeamError> {
        let work = self.work_mut(task)?;
        if !matches!(work.stage, Stage::Stuck) {
            return Err(TeamError::NotStuck);
        }
        work.stage = Stage::Open;
        work.agents_left = 1;
        Ok(())
    }
}
