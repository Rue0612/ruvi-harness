//! What the user decides about a task that its agents gave up on (harness
//! decision `0098`).

use std::fmt::Write as _;

use serde_json::{Value, json};

use super::{Doing, NOTHING, question};
use crate::agents_map_cards::{OPEN, count};
use crate::plan_text::Edit;
use crate::team_list::Task;
use crate::team_map_cards::{RETRY, tokens};
use crate::team_map_drafts::EDIT;

/// What the question sends to go on without the task.
const LEAVE_OUT: &str = "leave_out";
/// What it sends about the text that the planner proposes for the task.
const READ_FIX: &str = "read_fix";
const USE_FIX: &str = "use_fix";
/// Why the daemon says that an agent closed, when its test kept failing.
const SAME_FAILURE: &str = "same_failure";

/// Why each agent gave up on `task`, what it spent, and which test judged
/// them.
fn story(task: &Task) -> String {
    let why = |why: &str| match why {
        SAME_FAILURE => "its test failed the same way too many times",
        "limit" => "it reached its token limit",
        "unsafe" => "its work could not be tested safely",
        "stopped" => "you stopped it",
        "asked_for_help" => "it asked for help",
        "refused_work" => "it can't build on work that you accepted",
        _ => "it ended before its work was done",
    };
    let mut text = format!("{}\n", task.goal);
    for closed in task.closed() {
        let _ = write!(text, "\n{}: {}", closed.agent, why(&closed.why));
        if let Some(spent) = closed.tokens.filter(|spent| *spent > 0) {
            let _ = write!(text, ", {} tokens", tokens(spent));
        }
    }
    if !task.test.is_empty() {
        let last = task.closed().last();
        let failing = last.is_some_and(|closed| closed.why == SAME_FAILURE);
        let label = if failing { "Failing" } else { "Test" };
        let _ = write!(text, "\n\n{label}: {}", task.test);
    }
    text
}

impl Doing {
    /// Asks what to do with a task that its agents gave up on.
    pub(super) async fn decide(self, task: Task, on_task: Value) {
        let title = if task.is_stopped() {
            format!("{}: you stopped its agent", task.id)
        } else {
            format!("{}: its agents gave up", task.id)
        };
        let last = task.closed().last().map(|closed| closed.agent.clone());
        let mut choices = vec![(NOTHING, "Nothing now")];
        let mut story = story(&task);
        if let Some(fix) = &task.fix {
            story += "\n\nAnother text for it waits for your yes.";
            if !self.map.plans.is_read(fix) {
                story += " You did not read it.";
            }
            choices.push((READ_FIX, "Read the new text"));
            choices.push((USE_FIX, "Use the new text, with a new agent"));
        }
        if last.is_some() {
            choices.push((OPEN, "Read what the last one did"));
        }
        choices.push((EDIT, "Change the task in the plan"));
        choices.push((RETRY, "Try with a new agent"));
        choices.push((LEAVE_OUT, "Leave this task out"));
        let question = question(&title, &story, &choices);
        match self.ask(question).await.as_deref() {
            Some(READ_FIX) => self.read_fix(&task.id).await,
            Some(USE_FIX) => {
                let named = json!({ "goal": self.about.goal, "task": task.id, "hash": task.fix });
                let called = self.call("team/use_fix", named).await;
                self.tell(called).await;
            }
            Some(OPEN) => self.open(last).await,
            Some(EDIT) => self.edit_task(task).await,
            Some(RETRY) => {
                let called = self.call("team/retry", on_task).await;
                self.tell(called).await;
            }
            Some(LEAVE_OUT) => self.leave_out(task, on_task).await,
            _ => {}
        }
    }

    /// Opens the pages of the plan as it would be, on that of `task`.
    async fn read_fix(self, task: &str) {
        let named = json!({ "goal": self.about.goal, "fix": task });
        let plan = self.call("team/plan", named).await;
        let plan = plan.and_then(|plan| serde_json::from_value(plan).map_err(|e| e.to_string()));
        match plan {
            Ok(plan) => {
                let about = (self.about.name.clone(), Some(task));
                self.show_pages(plan, about).await;
            }
            Err(problem) => self.warn(problem).await,
        }
    }

    /// Goes on without `task`. Asks again when others go with it.
    async fn leave_out(self, task: Task, on_task: Value) {
        if !task.built_on.is_empty() {
            let others = count(task.built_on.len(), "task");
            let question = question(
                &format!("Leave {} out?", task.id),
                &format!(
                    "{others} can't be done without it, and would be left out too:\n\n{}\n\n\
                     Their agents end. What they did stays in their chats.",
                    task.built_on.join("\n")
                ),
                &[(NOTHING, "Not now"), (LEAVE_OUT, "Leave them all out")],
            );
            if self.ask(question).await.as_deref() != Some(LEAVE_OUT) {
                return;
            }
        }
        let called = self.call("team/leave_out", on_task).await;
        self.tell(called).await;
    }

    /// Opens the text of the plan in a tab, on the line of `task`, the only
    /// one that can change there. Each `:w` sends it.
    pub(super) async fn edit_task(self, task: Task) {
        let plan = match self.plan().await {
            Ok(plan) => plan,
            Err(problem) => return self.warn(problem).await,
        };
        let (Some(hash), Some(text)) = (plan.hash, plan.text) else {
            return;
        };
        self.open_text(Edit {
            socket: self.socket.clone(),
            goal: self.about.goal.clone(),
            task: Some(task.id),
            hash,
            text,
        })
        .await;
    }
}

#[cfg(test)]
#[path = "plugin_stuck_tests.rs"]
pub(super) mod tests;
