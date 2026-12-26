//! The map for the minimap over a team agent's chat (decision `0049`): the
//! project, its goals and their agents, with the chat's own active. Ruvi
//! draws it as it draws the minimap of a review.

use std::path::Path;

use ruvi_harnessd::backend::permission::cut_chars;
use serde_json::{Value, json};

use crate::agents_map_cards::project_name;
use crate::team_list::{Goal, Task, Teams};

/// Most nodes Ruvi takes (`:help plugin-api`).
const MAX_NODES: usize = 64;
/// Longest title and group Ruvi takes.
const MAX_TITLE: usize = 80;
const MAX_GROUP: usize = 48;

/// The map around `task` of `goal`: of the whole project, or of the goal
/// alone when that is too much. `None` when even that is.
pub fn minimap(teams: &Teams, goal: &Goal, task: &Task) -> Option<Value> {
    let beside = |other: &&Goal| {
        other.id == goal.id || (other.repo_root == goal.repo_root && !other.is_over())
    };
    let all: Vec<_> = teams.goals.iter().filter(beside).collect();
    let goals = [all, vec![goal]];
    let goals = goals.into_iter().find(|goals| size(goals) <= MAX_NODES)?;
    let title = project_title(&goal.repo_root);
    let mut map = Map {
        nodes: vec![json!({ "id": ROOT, "title": title })],
        edges: Vec::new(),
    };
    for goal in goals {
        map.goal(goal, teams.team_of(goal, None));
    }
    Some(json!({
        "title": title,
        "nodes": map.nodes,
        "edges": map.edges,
        "active": if has_agents(goal) { task_id(goal, task) } else { goal_id(goal) },
    }))
}

/// The id of the project's node.
const ROOT: &str = "p";

struct Map {
    nodes: Vec<Value>,
    edges: Vec<Value>,
}

impl Map {
    fn goal(&mut self, goal: &Goal, team: Option<&str>) {
        let team = team.map(|team| title(team, MAX_GROUP));
        self.node(ROOT, &goal_id(goal), &goal.name, team.as_deref());
        for task in goal.tasks.iter().filter(|_| has_agents(goal)) {
            let last = task.closed().last().map(|closed| &closed.agent);
            let name = task.agent.as_ref().or(last).unwrap_or(&task.id);
            self.node(&goal_id(goal), &task_id(goal, task), name, team.as_deref());
        }
    }

    fn node(&mut self, from: &str, id: &str, name: &str, team: Option<&str>) {
        let mut node = json!({ "id": id, "title": title(name, MAX_TITLE) });
        if let Some(team) = team {
            node["group"] = json!(team);
        }
        self.nodes.push(node);
        self.edges.push(json!({ "from": from, "to": id }));
    }
}

/// How many nodes the map of `goals` has, with the project's.
fn size(goals: &[&Goal]) -> usize {
    let agents = goals.iter().filter(|goal| has_agents(goal));
    1 + goals.len() + agents.map(|goal| goal.tasks.len()).sum::<usize>()
}

/// Whether the agents of `goal` have nodes: the one of a single task is
/// the goal's own card, as on the map.
fn has_agents(goal: &Goal) -> bool {
    goal.tasks.len() > 1
}

fn goal_id(goal: &Goal) -> String {
    format!("g/{}", goal.id)
}

fn task_id(goal: &Goal, task: &Task) -> String {
    format!("w/{}/{}", goal.id, task.id)
}

fn project_title(root: &Path) -> String {
    title(&project_name(root), MAX_TITLE)
}

/// `text` on one line of at most `max` characters.
fn title(text: &str, max: usize) -> String {
    cut_chars(&text.replace(char::is_control, " "), max)
}

#[cfg(test)]
#[path = "team_minimap_tests.rs"]
mod tests;
