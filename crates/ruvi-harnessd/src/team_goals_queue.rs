//! Goals of one project that want the same code take turns (decision
//! `0040`).

use collective::plan::Task;

use super::{Goal, Goals, Kept, number};

impl Kept {
    /// Whether no task of another goal goes before `task` of goal `id`.
    fn has_turn(&self, id: &str, task: &Task) -> bool {
        let Some(goal) = self.goals.get(id) else {
            return false;
        };
        !self.goals.iter().any(|(other_id, other)| {
            other_id != id
                && other.repo_root == goal.repo_root
                && !other.is_over()
                && other.team.goes_before(task, number(other_id) < number(id))
        })
    }

    /// The tasks of goal `id` that an agent may open for now, or `None` when
    /// the goal is over.
    fn ready(&self, id: &str) -> Option<Vec<String>> {
        let goal = self.goals.get(id).filter(|goal| !goal.is_over())?;
        let ready = goal.team.ready();
        let tasks = goal.team.plan().tasks.iter();
        let with_turn =
            tasks.filter(|task| ready.contains(&task.id.as_str()) && self.has_turn(id, task));
        Some(with_turn.map(|task| task.id.clone()).collect())
    }
}

impl Goals {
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
        if !ready.iter().any(|ready| ready == task) {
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
