//! Goals of one project that want the same code take turns (decision
//! `0040`).

use std::path::Path;

use collective::plan::Task;

use serde_json::{Value, json};

use super::{Goal, Goals, Kept, number};
use crate::hidden_chars::show_hidden;

impl Kept {
    /// The other goals with a task that goes before `task` of `goal`, which
    /// has this `id`.
    fn before<'a>(
        &'a self,
        id: &'a str,
        goal: &'a Goal,
        task: &'a Task,
    ) -> impl Iterator<Item = (&'a String, &'a Goal)> {
        self.goals.iter().filter(move |(other_id, other)| {
            *other_id != id
                && other.repo_root == goal.repo_root
                && !other.is_over()
                && other.team.goes_before(task, number(other_id) < number(id))
        })
    }

    /// The goals that `task` of goal `id` waits for, the oldest first. Only
    /// while nothing else holds the task back.
    pub(super) fn waits_for_json(&self, id: &str, task: &str) -> Vec<Value> {
        let Some(goal) = self.goals.get(id) else {
            return Vec::new();
        };
        let ready = !goal.is_over() && goal.team.ready().contains(&task);
        let Some(task) = goal.team.plan().task(task).filter(|_| ready) else {
            return Vec::new();
        };
        let mut before: Vec<_> = self.before(id, goal, task).collect();
        before.sort_by_key(|(id, _)| number(id));
        let named = before.into_iter().map(|(id, goal)| {
            let name = show_hidden(&goal.team.plan().goal);
            json!({ "goal": id, "name": name })
        });
        named.collect()
    }

    /// The tasks of goal `id` that an agent may open for now, or `None` when
    /// the goal is over.
    pub(super) fn ready(&self, id: &str) -> Option<Vec<String>> {
        let goal = self.goals.get(id).filter(|goal| !goal.is_over())?;
        let ready = goal.team.ready();
        let tasks = goal.team.plan().tasks.iter();
        let with_turn = tasks.filter(|task| {
            ready.contains(&task.id.as_str()) && self.before(id, goal, task).next().is_none()
        });
        Some(with_turn.map(|task| task.id.clone()).collect())
    }
}

impl Goals {
    /// Whether a task of a goal has `agent` of `root` at work now.
    #[must_use]
    pub fn at_work(&self, root: &Path, agent: &str) -> bool {
        let kept = self.lock();
        let mut goals = kept.goals_of(root);
        goals.any(|goal| !goal.is_over() && goal.working().iter().any(|(_, its)| its == agent))
    }

    /// The goal that gave `agent` of `root` a task which is not over, also
    /// while the agent is closed: it waits for others, or for the user.
    #[must_use]
    pub fn goal_with(&self, root: &Path, agent: &str) -> Option<String> {
        let kept = self.lock();
        let mut goals = kept.goals_of(root);
        let goal = goals.find(|goal| !goal.is_over() && goal.team.has_agent(agent))?;
        Some(show_hidden(&goal.team.plan().goal))
    }

    /// The tasks of goal `id` that an agent may open for now, or `None` when
    /// the goal is over.
    #[must_use]
    pub fn ready(&self, id: &str) -> Option<Vec<String>> {
        self.lock().ready(id)
    }

    /// Has `give` hand `task` of goal `id` to an agent that just opened, when
    /// the task may still start. `false` when it did not start.
    #[must_use]
    pub fn start(&self, id: &str, task: &str, give: impl FnOnce(&mut Goal) -> bool) -> bool {
        // Asked and given under one lock, so two goals never both get a turn.
        let mut kept = self.lock();
        let ready = kept.ready(id).unwrap_or_default();
        if kept.frozen || !ready.iter().any(|ready| ready == task) {
            return false;
        }
        let started = kept.goals.get_mut(id).is_some_and(|goal| {
            let started = give(goal);
            self.save(id, goal);
            started
        });
        drop(kept);
        self.changes.tell();
        started
    }
}

#[cfg(test)]
#[path = "team_goals_queue_tests.rs"]
mod tests;
