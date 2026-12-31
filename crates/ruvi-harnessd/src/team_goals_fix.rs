//! What happens when a task of a goal is stuck and an agent planned that goal
//! (decision `0139`): the project's chat hears it once, and may propose
//! another text for that task. Nothing changes before the user's yes.

use std::collections::{BTreeMap, BTreeSet};

use collective::plan::{LineProblem, Plan, Task};
use collective::team::{ChangeError, HelpReason, TaskState, Why};
use serde::{Deserialize, Serialize};

use super::Goal;
use super::drafts::{DraftError, text_hash};
use crate::hidden_chars::{show_hidden, show_hidden_lines};

/// Said of a text that is the plan as it is.
const NOTHING_NEW: &str = "this is the plan as it is: change the task that is stuck";

/// What a goal keeps of the agent that planned it.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Planner {
    /// `None` when the user started the goal with a plan of their own.
    pub by: Option<String>,
    /// The tasks whose failure it heard of.
    asked: BTreeSet<String>,
    /// What it proposes in the place of tasks that are stuck.
    fixes: BTreeMap<String, Task>,
}

/// What the planner hears of a task that is stuck.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct StuckTask {
    pub task: String,
    /// What the goal is called.
    pub goal: String,
    /// Why the last agent gave up. A test's words may be in it, so it is
    /// data.
    pub why: String,
}

/// Why an agent gave up, when another text of its task may help.
fn mendable(why: &Why) -> Option<String> {
    let help = |reason: &HelpReason| match reason {
        HelpReason::ContractDoesNotFit => "it says that a contract does not fit the task",
        HelpReason::TestCannotPass => "it says that the test can't pass",
        HelpReason::NeedsOtherCode => "it says that it has to change code of another task",
        HelpReason::Lost => "it did not know how to go on",
    };
    Some(match why {
        Why::SameFailure(failure) => {
            let at = failure
                .at
                .as_ref()
                .map(|at| format!(" at {}", show_hidden(at)));
            let message = show_hidden_lines(&failure.message);
            format!(
                "the test kept failing{}:\n{message}",
                at.unwrap_or_default()
            )
        }
        Why::Limit => "it reached its limit of tokens".to_owned(),
        Why::AskedForHelp(reason) => help(reason).to_owned(),
        Why::RefusedWork { task, test } => format!(
            "it can't build on the work of `{}`: `{}` fails",
            show_hidden(task),
            show_hidden(test)
        ),
        Why::Ended | Why::Stopped | Why::Unsafe => return None,
    })
}

impl Goal {
    fn is_stuck(&self, task: &str) -> bool {
        self.team.state(task) == Some(TaskState::Stuck)
    }

    /// Whether `agent` wrote its plan.
    pub(crate) fn is_planned_by(&self, agent: &str) -> bool {
        self.planner.by.as_deref() == Some(agent)
    }

    /// A stuck task that `agent`, which wrote the plan, did not hear of.
    pub(crate) fn wakes(&self, agent: &str) -> Option<StuckTask> {
        if !self.is_planned_by(agent) || self.is_over() || self.team.paused().is_some() {
            return None;
        }
        let mut tasks = self.team.plan().tasks.iter();
        tasks.find_map(|task| {
            if !self.is_stuck(&task.id) || self.planner.asked.contains(&task.id) {
                return None;
            }
            let last = self.team.work(&task.id)?.closed().last()?;
            Some(StuckTask {
                task: task.id.clone(),
                goal: show_hidden(&self.team.plan().goal),
                why: mendable(&last.why)?,
            })
        })
    }

    /// The planner hears of `task` now, and not again.
    pub(crate) fn planner_is_asked(&mut self, task: &str) {
        self.planner.asked.insert(task.to_owned());
    }

    /// The stuck task that `text`, the whole plan, has another text for.
    /// Nothing is kept.
    ///
    /// # Errors
    ///
    /// When no task is stuck, or what is wrong with the text.
    pub(crate) fn try_fix(&self, text: &str) -> Result<Task, DraftError> {
        let plan = self.team.plan();
        let stuck = plan.tasks.iter().map(|task| task.id.clone());
        let stuck: Vec<String> = stuck.filter(|id| self.is_stuck(id)).collect();
        let mut wrong = None;
        for id in stuck {
            let mut team = self.team.clone();
            match team.change_task(&id, text) {
                Ok(()) => {
                    let new = team.plan().task(&id).cloned();
                    let new = new.filter(|new| plan.task(&id) != Some(new));
                    return new.ok_or_else(|| {
                        let message = NOTHING_NEW.to_owned();
                        DraftError::Invalid(vec![LineProblem { line: 1, message }])
                    });
                }
                Err(ChangeError::Team(err)) => return Err(err.into()),
                Err(ChangeError::Text(problems)) => {
                    wrong.get_or_insert(DraftError::Invalid(problems));
                }
            }
        }
        Err(wrong.unwrap_or(DraftError::NothingStuck))
    }

    /// Keeps that text of the task for the user. Returns the task's id.
    ///
    /// # Errors
    ///
    /// Those of [`Self::try_fix`].
    pub(crate) fn propose_fix(&mut self, text: &str) -> Result<String, DraftError> {
        let new = self.try_fix(text)?;
        let id = new.id.clone();
        self.planner.fixes.insert(id.clone(), new);
        Ok(id)
    }

    /// The plan with the text proposed for `task`, while that is stuck.
    pub(crate) fn fixed(&self, task: &str) -> Option<Plan> {
        let fix = self
            .planner
            .fixes
            .get(task)
            .filter(|_| self.is_stuck(task))?;
        let mut plan = self.team.plan().clone();
        *plan.tasks.iter_mut().find(|t| t.id == task)? = fix.clone();
        Some(plan)
    }

    /// The hash that a yes to that text must name.
    pub(super) fn fix_hash(&self, task: &str) -> Option<String> {
        Some(text_hash(&self.fixed(task)?.to_toml().ok()?))
    }

    /// The user wants that text, the one of `hash`, and one more agent on
    /// `task`.
    ///
    /// # Errors
    ///
    /// When it is another one now, or doesn't fit the plan any more.
    pub(crate) fn use_fix(&mut self, task: &str, hash: &str) -> Result<(), DraftError> {
        let plan = self.fixed(task).ok_or(DraftError::Changed)?;
        let text = plan.to_toml().map_err(|_| DraftError::Changed)?;
        if text_hash(&text) != hash {
            return Err(DraftError::Changed);
        }
        let (_, now) = self.text().ok_or(DraftError::Changed)?;
        self.change_task(task, &now, &text)?;
        Ok(self.team.retry(task)?)
    }

    /// `task` has another text: what was proposed for it goes.
    pub(super) fn forget_fix(&mut self, task: &str) {
        self.planner.fixes.remove(task);
    }
}

#[cfg(test)]
#[path = "team_goals_fix_tests.rs"]
mod tests;
