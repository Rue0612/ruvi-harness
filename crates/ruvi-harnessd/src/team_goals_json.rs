//! How `agent/list` tells a goal and its tasks.

use collective::plan::Task;
use collective::team::{Closed, GoalState, TaskState, Why};
use serde_json::{Value, json};

use super::Goal;
use crate::hidden_chars::show_hidden;

impl Goal {
    pub(super) fn to_json(&self, id: &str) -> Value {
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
            "areas": self.areas,
            "place": self.place,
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
            "owns": task.owns,
            "after": task.after,
            "provides": task.provides,
            "needs": task.needs,
            "test": task.test.name,
            "area": self.task_areas.get(&task.id),
            "place": self.task_places.get(&task.id),
            "agent": work.and_then(|work| {
                let had = work.in_review().or_else(|| work.done_by());
                work.agent().or(had)
            }),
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
