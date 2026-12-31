//! What the user does with one agent of a goal, and writes to all of them
//! (harness decision `0099`).

use ruvi_plugin_sdk::protocol::ConfirmKind;
use serde_json::json;

use super::{Doing, NOTHING, question};
use crate::team_list::Task;
use crate::team_map_cards::{GO_ON_AGENT, REPLACE, STOP_AGENT};

impl Doing {
    /// Does `action` with the agent of `task`. Asks first when the agent
    /// ends.
    pub(super) async fn steer(self, action: &str, task: Task) {
        let agent = task.agent.as_deref().unwrap_or(&task.id);
        let (method, sure) = match action {
            STOP_AGENT => (
                "team/stop_agent",
                Some((
                    format!("Stop {agent}?"),
                    "It ends. The other agents go on, and you decide what to do with its task. \
                     What it did stays in its chat.",
                    "Stop it",
                )),
            ),
            REPLACE => (
                "team/replace_agent",
                Some((
                    format!("A new agent in the place of {agent}?"),
                    "It ends, and a new one does the task from the start, which spends its \
                     tokens again. What it did stays in its chat.",
                    "Give the task to a new agent",
                )),
            ),
            GO_ON_AGENT => ("team/go_on_agent", None),
            _ => ("team/pause_agent", None),
        };
        if let Some((title, message, yes)) = sure {
            let message = format!("Its task: {}\n\n{message}", task.goal);
            let mut question = question(&title, &message, &[(NOTHING, "Not now"), (action, yes)]);
            question.kind = ConfirmKind::Caution;
            if self.ask(question).await.as_deref() != Some(action) {
                return;
            }
        }
        // The service refuses it when the task has another agent by now.
        let on = json!({ "goal": self.about.goal, "task": task.id, "agent": task.agent });
        let called = self.call(method, on).await;
        self.tell(called).await;
    }

    /// Sends what the user wrote to every agent of the goal.
    pub(super) async fn write_all(self, text: &str) {
        let params = json!({ "goal": self.about.goal, "text": text });
        let called = self.call("team/write", params).await;
        self.tell(called).await;
    }
}

#[cfg(test)]
#[path = "plugin_steer_tests.rs"]
mod tests;
