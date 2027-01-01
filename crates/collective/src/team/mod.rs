//! Who works on what in a team (`docs/collective-design.md` §3, decision
//! `0032`): which task of an approved [`Plan`] starts next, when an agent
//! counts as stuck, and when the user has to decide.
//!
//! Pure data and functions, with no I/O. Whoever runs the agents tells a
//! [`Team`] what happened and does what it answers. News comes from other
//! threads and may be late, so it names its agent: news of one that no
//! longer has the task is refused.

pub mod areas;
mod asks;
mod brief;
pub mod contracts;
mod decide;
pub mod names;
mod queue;
mod saved;
mod start_map;
mod steer;
pub mod suggest;
mod talk;
mod talk_answers;
mod talk_turns;
mod together;
mod work;

#[cfg(test)]
mod access_tests;
#[cfg(test)]
mod areas_tests;
#[cfg(test)]
mod asks_tests;
#[cfg(test)]
mod brief_tests;
#[cfg(test)]
mod decide_tests;
#[cfg(test)]
mod queue_tests;
#[cfg(test)]
mod saved_tests;
#[cfg(test)]
mod start_map_tests;
#[cfg(test)]
mod steer_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod together_tests;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::plan::{Plan, Problem, Task};

pub use self::asks::{AccessLimits, Asked, Asks, Call, MAX_ASKS, TOOL_REQUEST_ACCESS};
pub use self::brief::{brief, keep_contracts, try_again};
pub use self::decide::ChangeError;
use self::saved::SavedTeam;
pub use self::start_map::{START_MAP_BYTES, start_map};
pub use self::steer::MAX_SAID;
use self::talk::{Agreement, Mail, OPEN_LETTER};
pub use self::talk::{Answer, TOOL_TEAM_FORM};
pub use self::talk_answers::{FormError, HelpReason, Question};
pub use self::talk_turns::AfterTurn;
pub use self::together::{Code, GoesBack, Together};
pub use self::work::{Closed, Failure, Why, Work};
use self::work::{MAX_SAME_FAILURES, Stage};

/// Where a task is, as the map shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    /// Tasks before it are not accepted yet.
    Waiting,
    /// It starts as soon as an agent may open.
    Next,
    /// It could start, but the user paused it or the whole team.
    Paused,
    /// Its agent works on it.
    Working,
    /// Its agent wants to make a call that needs the user's yes.
    NeedsYes,
    /// Its test passes with its work alone. It waits to be tested with the
    /// work of the tasks whose contracts it uses.
    Joining,
    /// Its test passes, and the user has not accepted it yet.
    NeedsReview,
    /// Its agents gave up, and the user decides.
    Stuck,
    /// The user accepted it.
    Done,
    /// The user wants the goal without it.
    LeftOut,
}

/// Where the whole goal is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalState {
    /// No agent works: it waits for the user or for a free agent.
    Waiting,
    /// Some agent works, or tasks are tested together.
    Running,
    /// No new agent opens until the user goes on.
    Paused,
    /// Every task is accepted or left out.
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
    /// The task goes on already.
    #[error("the task is not paused")]
    NotPaused,
    /// The user wrote no words.
    #[error("there is nothing to send")]
    NothingSaid,
    /// The user wrote more to all the agents than each new one should read.
    #[error("you wrote more than {MAX_SAID} characters to the agents of this goal")]
    SaidTooMuch,
    /// The agent of the task did not ask for that, or not any more.
    #[error("the task does not wait for that answer")]
    NotAsked,
    /// A second new name while the first one waits.
    #[error(
        "you asked the user for a new name in this contract already: wait for that answer first"
    )]
    NameAsked,
}

/// A plan that runs. Reading a saved one checks it again.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "SavedTeam")]
pub struct Team {
    plan: Plan,
    work: BTreeMap<String, Work>,
    paused: Option<String>,
    /// What the agents agreed on the contracts since the plan.
    agreements: BTreeMap<String, Agreement>,
    /// What the user wrote to all the agents.
    said: Vec<String>,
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
            agreements: BTreeMap::new(),
            said: Vec::new(),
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
        if work.asks().next().is_some() {
            return Some(TaskState::NeedsYes);
        }
        Some(match work.stage {
            Stage::Open if !self.may_start(task) => TaskState::Waiting,
            Stage::Open | Stage::Back { .. } if self.is_held(task) => TaskState::Paused,
            Stage::Open | Stage::Back { .. } => TaskState::Next,
            Stage::Joining { .. } => TaskState::Joining,
            Stage::Working { .. } => TaskState::Working,
            Stage::Review { .. } => TaskState::NeedsReview,
            Stage::Stuck => TaskState::Stuck,
            Stage::Done => TaskState::Done,
            Stage::LeftOut => TaskState::LeftOut,
        })
    }

    /// Whether every task before `task` is accepted.
    fn may_start(&self, task: &str) -> bool {
        let find = |id: &str| self.plan.tasks.iter().find(|task| task.id == id);
        let done = |id: &String| self.work.get(id).is_some_and(Work::is_done);
        find(task).is_some_and(|task| task.after.iter().all(done))
    }

    /// The tasks a new agent may open for now, in the plan's order.
    #[must_use]
    pub fn ready(&self) -> Vec<&str> {
        let ids = self.plan.tasks.iter().map(|task: &Task| task.id.as_str());
        let open = |id: &&str| {
            let work = self.work.get(*id);
            work.is_some_and(|work| matches!(work.stage, Stage::Open))
        };
        ids.filter(|id| self.state(id) == Some(TaskState::Next) && open(id))
            .collect()
    }

    /// Where the goal is.
    #[must_use]
    pub fn goal_state(&self) -> GoalState {
        let mut works = self.work.values();
        if works.clone().all(Work::is_settled) {
            GoalState::Done
        } else if self.paused.is_some() {
            GoalState::Paused
        } else if works.any(|work| work.agent().is_some()) || self.to_test_together().is_some() {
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
        if !self.work.contains_key(task) {
            return Err(TeamError::Unknown);
        }
        if !self.ready().contains(&task) {
            return Err(TeamError::NotReady);
        }
        let work = self.work_mut(task)?;
        work.give(agent);
        work.code = None;
        work.mail = Mail::default();
        work.asks.clear();
        self.join_talks(task);
        Ok(())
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
        work.failed += 1;
        if same < MAX_SAME_FAILURES {
            return Ok(AfterFailure::TryAgain);
        }
        self.close(task, agent, Why::SameFailure(failure))
    }

    /// `agent` closes without finishing `task`.
    ///
    /// # Errors
    ///
    /// When the task is not with that agent.
    pub fn close(&mut self, task: &str, agent: &str, why: Why) -> Result<AfterFailure, TeamError> {
        let after = self.work_mut(task)?.close(agent, why)?;
        self.leave_talks(task);
        Ok(after)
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
        work.asks.clear();
        work.counted = work.tokens;
        work.stage = Stage::Open;
        self.leave_talks(task);
        Ok(())
    }

    /// The test of `task` passes with the work of `agent` alone. The user
    /// reviews it, unless it has to be tested with the work of others first.
    ///
    /// # Errors
    ///
    /// When the task is not with that agent.
    pub fn passed(&mut self, task: &str, agent: &str) -> Result<(), TeamError> {
        let work = self.work_mut(task)?;
        let failures = std::mem::take(work.failures_of(agent)?);
        work.asks.clear();
        let agent = agent.to_owned();
        let alone = work.code.as_ref().is_none_or(|code| code.with.is_empty());
        work.stage = if alone {
            Stage::Review { agent }
        } else {
            Stage::Joining { agent, failures }
        };
        if self.has_news(task) {
            // It came while the test ran.
            self.call_back(task, OPEN_LETTER);
        }
        Ok(())
    }

    /// The user accepted `task`.
    ///
    /// # Errors
    ///
    /// When it does not wait for a review.
    pub fn accept(&mut self, task: &str) -> Result<(), TeamError> {
        let work = self.work_mut(task)?;
        let Stage::Review { agent } = &work.stage else {
            return Err(TeamError::NotInReview);
        };
        work.done_by = Some(agent.clone());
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
        work.failed = 0;
        self.doubt_users(task);
        let work = self.work(task).and_then(Work::agent);
        work.ok_or(TeamError::NotItsAgent)
    }
}
