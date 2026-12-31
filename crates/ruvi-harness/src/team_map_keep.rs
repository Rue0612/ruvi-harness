//! The cards of the project's tab whose work can go in the plan, or be
//! another task of it (decision `0132`).

use super::Drawing;
use crate::agents_map_cards::OnMap;
use crate::roadmap_cards::Status;
use crate::roadmap_keep::{FreeTask, KEEP, Work, Worker};
use crate::team_list::{Goal, OnTeam};
use crate::team_map_cards::action;

impl Drawing<'_, '_> {
    /// The tasks that nobody works on and are not done, in the plan's order.
    pub(super) fn free_to_take(&self) -> Vec<FreeTask> {
        let rows = self.scene.plan.rows();
        let free = self.scene.own.map(|own| self.free_tasks(own));
        let free = free.unwrap_or_default().into_iter().map(|at| &rows[at]);
        free.filter(|row| row.status != Status::Done)
            .filter_map(|row| {
                Some(FreeTask {
                    id: row.task.id.clone()?,
                    number: row.task.number.clone(),
                    name: row.task.name.clone(),
                    status: row.status,
                })
            })
            .collect()
    }

    /// Lets the card at `node` change its `task`, by its place in the plan,
    /// when someone works on it.
    pub(super) fn offer_keep(&mut self, node: usize, task: Option<usize>) {
        let id = self.map.nodes[node]["id"].as_str().unwrap_or_default();
        let id = id.to_owned();
        let (agent, goal) = (self.map.agents.get(&id), self.map.teams.get(&id));
        let work = agent.map(of_agent).or_else(|| self.of_goal(goal?));
        let Some(mut work) = work else {
            return;
        };
        work.task = task.and_then(|at| self.scene.plan.rows()[at].task.id.clone());
        let keep = action(KEEP, &work.label(), &self.scene.keys.keep_task);
        if let Some(actions) = self.map.nodes[node]["actions"].as_array_mut() {
            actions.push(keep);
            self.map.keeps.works.insert(id, work);
        }
    }

    fn of_goal(&self, on: &OnTeam) -> Option<Work> {
        let goal = self.scene.teams.goals.iter().find(|g| g.id == on.goal)?;
        Some(Work {
            root: goal.repo_root.clone(),
            worker: Worker::Goal(goal.id.clone()),
            name: Some(goal.name.clone()),
            team: only_team(goal),
            task: None,
        })
    }
}

fn of_agent(agent: &OnMap) -> Work {
    Work {
        root: agent.repo_root.clone(),
        worker: Worker::Agent(agent.id.clone()),
        name: agent.does().map(str::to_owned),
        team: None,
        task: None,
    }
}

/// The team of a goal. A task has one team at most.
fn only_team(goal: &Goal) -> Option<String> {
    match &*goal.areas {
        [area] => Some(area.id.clone()),
        _ => None,
    }
}
