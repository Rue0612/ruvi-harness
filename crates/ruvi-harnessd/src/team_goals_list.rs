//! How `agent/list` tells a goal to the map.

use collective::plan::{Contract, Task};
use collective::team::{Closed, GoalState, TaskState, Why};
use serde_json::{Value, json};

use super::{Goal, Kept};
use crate::hidden_chars::show_hidden;
use crate::team_asks::call_json;

/// What the card of a task says about other goals.
#[derive(Default)]
pub(super) struct Others {
    /// Works that fail with its own.
    pub clashes: Vec<Value>,
    /// Those that go before it.
    pub waits_for: Vec<Value>,
}

impl Kept {
    /// What the card of `task` in goal `id` says about other goals.
    pub(super) fn others(&self, id: &str, task: &str) -> Others {
        Others {
            clashes: self.clashes_json(id, task),
            waits_for: self.waits_for_json(id, task),
        }
    }
}

impl Goal {
    /// `others` tells what the card of a task says about other goals.
    pub(super) fn to_json(&self, id: &str, others: impl Fn(&str) -> Others) -> Value {
        let tasks: Vec<Value> = self
            .team
            .plan()
            .tasks
            .iter()
            .map(|task| self.task_json(task, &others(&task.id)))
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
            "total": tasks.len() - count(TaskState::LeftOut),
            "running": count(TaskState::Working),
            "tokens": self.team.tokens(),
            "maxTokens": self.max_tokens,
            "doneAt": self.done_at,
            "areas": self.areas,
            "planTask": self.plan_task,
            "place": self.place,
            "chosen": self.chosen,
            "contracts": self.contracts_json(),
            "tasks": tasks,
        })
    }

    /// What crosses between its tasks: who writes each contract and who uses
    /// it.
    fn contracts_json(&self) -> Vec<Value> {
        let plan = self.team.plan();
        let with = |names: fn(&Task) -> &[String], name: &String| {
            let tasks = plan.tasks.iter().filter(|t| names(t).contains(name));
            tasks.map(|t| t.id.as_str()).collect::<Vec<_>>()
        };
        let contract = |contract: &Contract| {
            let name = &contract.name;
            json!({
                "name": name,
                "item": contract.item.to_string(),
                "signature": show_hidden(&contract.signature),
                "version": self.team.version(name),
                "owner": with(|t| &t.provides, name).first(),
                "users": with(|t| &t.needs, name),
            })
        };
        plan.contracts.iter().map(contract).collect()
    }

    fn task_json(&self, task: &Task, others: &Others) -> Value {
        let work = self.team.work(&task.id);
        let closed = work.map(|work| work.closed().iter().map(closed_json).collect::<Vec<_>>());
        // What the user leaves out with it.
        let is_stuck = self.team.state(&task.id) == Some(TaskState::Stuck);
        let built_on = is_stuck.then(|| self.team.built_on(&task.id));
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
            "agent": work.and_then(|work| work.its_agent().or_else(|| work.done_by())),
            "paused": work.is_some_and(collective::team::Work::is_paused),
            "tries": work.map(collective::team::Work::tries),
            "failed": work.map(collective::team::Work::failed),
            "tokens": work.map(collective::team::Work::tokens),
            "closed": closed,
            "fix": self.fix_hash(&task.id),
            "builtOn": built_on.unwrap_or_default(),
            "asks": work.map(|work| work.asks().map(call_json).collect::<Vec<_>>()),
            "clashes": others.clashes,
            "waitsFor": others.waits_for,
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
        TaskState::NeedsYes => "needs_yes",
        TaskState::Joining => "joining",
        TaskState::NeedsReview => "needs_review",
        TaskState::Stuck => "stuck",
        TaskState::Done => "done",
        TaskState::LeftOut => "left_out",
    }
}

fn closed_json(closed: &Closed) -> Value {
    let (why, failure) = match &closed.why {
        Why::SameFailure(failure) => ("same_failure", Some(failure)),
        Why::Limit => ("limit", None),
        Why::Ended => ("ended", None),
        Why::Stopped => ("stopped", None),
        Why::Unsafe => ("unsafe", None),
        Why::AskedForHelp(_) => ("asked_for_help", None),
        Why::RefusedWork { .. } => ("refused_work", None),
    };
    json!({
        "agent": closed.agent,
        "why": why,
        "tokens": closed.tokens,
        "failure": failure.map(|f| json!({ "message": f.message, "at": f.at })),
    })
}
