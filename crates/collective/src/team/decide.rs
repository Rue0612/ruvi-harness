//! What the user decides about a task that its agents gave up on (decision
//! `0098`): one more agent, another text in the plan, or no such task.

use super::work::Stage;
use super::{Team, TeamError, Work};
use crate::plan::{LineProblem, Plan, Task};

impl Team {
    /// The user wants one more agent on `task`.
    ///
    /// # Errors
    ///
    /// When it is not stuck.
    pub fn retry(&mut self, task: &str) -> Result<(), TeamError> {
        self.stuck(task)?;
        let work = self.work_mut(task)?;
        work.stage = Stage::Open;
        work.paused = false;
        work.agents_left = 1;
        work.failed = 0;
        Ok(())
    }

    /// The tasks that can't be done without `task`, in the plan's order:
    /// those that come after it or use what it writes, directly or through
    /// others. What the user accepted stays.
    #[must_use]
    pub fn built_on(&self, task: &str) -> Vec<&str> {
        let mut gone = vec![task];
        // Each round finds at least one more, or it was the last.
        loop {
            let more = self.plan.tasks.iter().find(|t| {
                !gone.contains(&t.id.as_str())
                    && !self.work.get(&t.id).is_some_and(Work::is_settled)
                    && gone.iter().any(|id| self.builds_on(t, id))
            });
            let Some(more) = more else {
                break;
            };
            gone.push(&more.id);
        }
        let tasks = self.plan.tasks.iter().map(|t| t.id.as_str());
        tasks
            .filter(|id| *id != task && gone.contains(id))
            .collect()
    }

    /// Whether `task` comes right after the one called `first`, or uses what
    /// that one writes.
    fn builds_on(&self, task: &Task, first: &str) -> bool {
        let writes = |t: &Task| t.provides.iter().any(|name| task.needs.contains(name));
        task.after.iter().any(|id| id == first) || self.plan.task(first).is_some_and(writes)
    }

    /// The user wants the goal without `task`, so also without those that are
    /// [`built_on`](Self::built_on) it. Returns the agents to close.
    ///
    /// # Errors
    ///
    /// When it is not stuck.
    pub fn leave_out(&mut self, task: &str) -> Result<Vec<String>, TeamError> {
        self.stuck(task)?;
        let gone: Vec<String> = self.built_on(task).into_iter().map(str::to_owned).collect();
        let mut open = Vec::new();
        for id in gone.iter().map(String::as_str).chain([task]) {
            open.extend(self.work_mut(id)?.leave_out());
            self.leave_talks(id);
        }
        Ok(open)
    }

    /// The user wrote `text` in the place of the whole plan, to change `task`
    /// alone. No agent starts.
    ///
    /// # Errors
    ///
    /// When it is not stuck, or what is wrong with the text.
    pub fn change_task(&mut self, task: &str, text: &str) -> Result<(), ChangeError> {
        self.stuck(task)?;
        let plan = Plan::read(text).map_err(ChangeError::Text)?;
        let mut problems = plan.only_changes(task, &self.plan, text);
        problems.extend(self.needs_what_is_out(&plan, task, text));
        if !problems.is_empty() {
            return Err(ChangeError::Text(problems));
        }
        self.plan = plan;
        Ok(())
    }

    /// The problem of a `task` that would wait for one that was left out.
    fn needs_what_is_out(&self, plan: &Plan, task: &str, text: &str) -> Option<LineProblem> {
        let changed = plan.task(task)?;
        let is_out = |id: &str| self.work.get(id).is_some_and(Work::is_left_out);
        let mut out = plan.tasks.iter().filter(|t| is_out(&t.id));
        let first = out.find(|t| self.builds_on(changed, &t.id))?;
        let message = format!(
            "task `{task}` can't build on `{}`: you left it out",
            first.id
        );
        Some(LineProblem {
            line: Plan::line_of_task(task, text),
            message,
        })
    }

    fn stuck(&self, task: &str) -> Result<(), TeamError> {
        match self.work.get(task).ok_or(TeamError::Unknown)?.stage {
            Stage::Stuck => Ok(()),
            _ => Err(TeamError::NotStuck),
        }
    }
}

/// Why a task keeps the text it has.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ChangeError {
    /// It does not wait for the user's decision.
    #[error(transparent)]
    Team(#[from] TeamError),
    /// The text is no plan, or changes more than the task.
    #[error("the plan is not valid")]
    Text(Vec<LineProblem>),
}
