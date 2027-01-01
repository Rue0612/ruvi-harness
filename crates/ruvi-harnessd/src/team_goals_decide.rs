//! What the user decides about a stuck task of a goal (decision `0098`).

use collective::team::{ChangeError, GoalState, TaskState, TeamError};

use super::Goal;
use super::drafts::{DraftError, text_hash};
use crate::chats::now;

impl Goal {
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

    /// The plan as text, for an editor, and the hash that a change of it must
    /// name.
    pub(crate) fn text(&self) -> Option<(String, String)> {
        let text = self.team.plan().to_toml().ok()?;
        let hash = text_hash(&text);
        Some((text, hash))
    }

    /// The user wants it without `task`, which is stuck. It ends when nothing
    /// is left to do. Returns the agents to close.
    ///
    /// # Errors
    ///
    /// When the task is not stuck.
    pub fn leave_out(&mut self, task: &str) -> Result<Vec<String>, TeamError> {
        let open = self.team.leave_out(task)?;
        if self.team.goal_state() == GoalState::Done {
            let mut tasks = self.team.plan().tasks.iter();
            if tasks.any(|t| self.team.state(&t.id) == Some(TaskState::Done)) {
                self.done_at = Some(now());
            } else {
                self.stop();
            }
        }
        Ok(open)
    }

    /// The user wrote `text` in the place of the plan of `hash`, to change
    /// `task`, which is stuck. Returns the new hash.
    ///
    /// # Errors
    ///
    /// When the plan is another one now, the task is not stuck, or the text
    /// is not good.
    pub fn change_task(
        &mut self,
        task: &str,
        hash: &str,
        text: &str,
    ) -> Result<String, DraftError> {
        if self.text().is_none_or(|(_, now)| now != hash) {
            return Err(DraftError::Changed);
        }
        self.team.change_task(task, text).map_err(|err| match err {
            ChangeError::Team(err) => DraftError::Team(err),
            ChangeError::Text(problems) => DraftError::Invalid(problems),
        })?;
        self.forget_fix(task);
        self.text().map(|(_, now)| now).ok_or(DraftError::Changed)
    }
}

#[cfg(test)]
#[path = "team_goals_decide_tests.rs"]
mod tests;
