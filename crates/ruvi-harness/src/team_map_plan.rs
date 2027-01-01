//! The tasks of the plan among the cards of the project's tab (decision
//! `0128`): on the map of their team or of the plan, and the column and the
//! stage of every card that is a piece of work.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ruvi_harnessd::backend::permission::cut_chars;
use serde_json::{Value, json};

use super::{Drawing, MIDDLE};
use crate::agents_map_cards::{MUTED, OnMap, WARN, card_id, span};
use crate::roadmap_cards::{Plan, READ_TASK, Status};
use crate::roadmap_places::places;
use crate::team_list::{Area, Goal, GoalState, uses};
use crate::team_map_cards::{
    ACCENT, Besides, Card, FOLDER, action, copy_tasks, need_you, tasks_bar,
};
use crate::team_places::{Slot, unnumbered};

/// The label of work that is not in the plan.
const NEW_WORK: &str = "NEW";
/// Longest label of a card, and the most tasks that one says it comes after:
/// Ruvi refuses more (`:help plugin-api`).
pub(super) const MAX_LABEL: usize = 24;
const MAX_AFTER: usize = 16;

/// A card that is a piece of work: it is on the board and the timeline too.
pub(super) struct Work {
    /// Its place among the cards.
    pub(super) node: usize,
    pub(super) status: Status,
    /// The place of its task in the plan.
    pub(super) task: Option<usize>,
}

/// What is on the map of a team besides its goals.
pub(super) struct Loose<'a> {
    agents: Vec<&'a OnMap>,
    /// The tasks nobody works on yet, by their places in the plan.
    tasks: Vec<usize>,
    /// How many of those wait for the user.
    review: usize,
}

impl Loose<'_> {
    pub fn is_empty(&self) -> bool {
        self.agents.is_empty() && self.tasks.is_empty()
    }

    pub fn counts(&self) -> Besides {
        let waiting = self.agents.iter().filter(|agent| agent.waits()).count();
        Besides {
            agents: self.agents.len(),
            tasks: self.agents.len() + self.tasks.len(),
            needs: waiting + self.review,
        }
    }
}

/// The id of the card that opens the map of the plan.
pub(super) fn plan_id(root: &Path) -> String {
    card_id("k", root)
}

/// The name of that map, and of the card in its middle.
pub(super) fn plan_map(root: &Path) -> String {
    card_id("K", root)
}

/// The column of a goal, which is one task whatever its pieces.
fn goal_status(goal: &Goal) -> Status {
    match goal.state {
        _ if goal.is_over() => Status::Done,
        _ if goal.needs() > 0 => Status::Review,
        GoalState::Waiting => Status::Waits,
        _ => Status::Doing,
    }
}

impl<'a> Drawing<'a, '_> {
    /// The plan of `root`, when it is this Ruvi's project and has one.
    pub(super) fn plan_of(&self, root: &Path) -> Option<&'a Plan> {
        let plan = Some(self.scene.plan).filter(|plan| !plan.rows().is_empty());
        plan.filter(|_| self.scene.own == Some(root))
    }

    /// Notes which tasks someone works on: their cards are those of the work.
    pub(super) fn find_workers(&mut self, own: &Path) {
        let agents = self.alone_in(own);
        let agents = agents.iter().filter_map(|agent| agent.plan_task.as_deref());
        let goals = self.goals_of(own);
        let goals = goals.iter().filter_map(|goal| goal.plan_task.as_deref());
        if let Some(plan) = self.plan_of(own) {
            self.worked = agents
                .chain(goals)
                .filter_map(|id| plan.place(id))
                .collect();
        }
    }

    /// The task of the plan that `agent` works on.
    pub(super) fn task_of(&self, agent: &OnMap) -> Option<usize> {
        let plan = self.plan_of(&agent.repo_root)?;
        plan.place(agent.plan_task.as_deref()?)
    }

    pub(super) fn status_of(&self, agent: &OnMap, task: Option<usize>) -> Status {
        let is_done = task.is_some_and(|at| self.scene.plan.rows()[at].status == Status::Done);
        if agent.waits() {
            Status::Review
        } else if agent.is_idle() && is_done {
            Status::Done
        } else {
            Status::Doing
        }
    }

    /// The tasks of `root` that nobody works on.
    pub(super) fn free_tasks(&self, root: &Path) -> Vec<usize> {
        let tasks = self.plan_of(root).map_or(0, |plan| plan.rows().len());
        (0..tasks).filter(|at| !self.worked.contains(at)).collect()
    }

    /// Whether the task at `at` is for the team `area`.
    fn is_for(&self, at: usize, area: &Area) -> bool {
        self.scene.plan.rows()[at].task.team.as_ref() == Some(&area.id)
    }

    /// The agents and the tasks left of a team, besides its goals.
    pub(super) fn loose(&self, area: &Area) -> Loose<'a> {
        let rows = self.scene.plan.rows();
        let mut agents = self.alone_in(&area.repo_root);
        agents.retain(|agent| self.task_of(agent).is_some_and(|at| self.is_for(at, area)));
        let mut tasks = self.free_tasks(&area.repo_root);
        tasks.retain(|at| self.is_for(*at, area) && rows[*at].status != Status::Done);
        let review = |at: &&usize| rows[**at].status == Status::Review;
        let review = tasks.iter().filter(review).count();
        Loose {
            agents,
            tasks,
            review,
        }
    }

    /// The teams of `areas` with something to do.
    pub(super) fn busy_teams<'b>(&self, areas: &[&'b Area], goals: &[&Goal]) -> BTreeSet<&'b str> {
        let has_goal = |area: &Area| goals.iter().any(|goal| uses(goal, &area.id));
        let busy = |area: &&&Area| has_goal(area) || !self.loose(area).is_empty();
        areas.iter().filter(busy).map(|area| &*area.id).collect()
    }

    /// The agents of `root` that work on no goal, and on no team's task.
    pub(super) fn no_team(&self, root: &Path) -> Vec<&'a OnMap> {
        let areas = self.areas_of(root);
        let has_team = |agent: &&OnMap| {
            let task = self.task_of(agent);
            task.is_some_and(|at| areas.iter().any(|area| self.is_for(at, area)))
        };
        let mut agents = self.alone_in(root);
        agents.retain(|agent| !has_team(agent));
        agents
    }

    /// The id of the card of the task at `at`. A plan written by hand may lack
    /// ids, and a place must not pass for the id of another task.
    fn task_id(&self, at: usize) -> String {
        match &self.scene.plan.rows()[at].task.id {
            Some(id) => card_id("k", Path::new(id)),
            None => card_id("n", Path::new(&at.to_string())),
        }
    }

    /// The places that the cards of `loose` prefer on the map of their team.
    pub(super) fn places_of(&self, loose: &Loose<'_>) -> Vec<(String, Vec<Slot>)> {
        let agents = loose.agents.iter().map(|agent| agent.card_id());
        let tasks = loose.tasks.iter().map(|at| self.task_id(*at));
        let ids = agents.chain(tasks);
        ids.map(|id| (id, unnumbered().collect())).collect()
    }

    /// Puts the cards of `loose` on `map`, the one of their team.
    pub(super) fn put_loose(
        &mut self,
        map: &str,
        loose: &Loose<'_>,
        places: &BTreeMap<String, Slot>,
    ) {
        for agent in &loose.agents {
            let id = agent.card_id();
            self.lone(&id, agent, Some(map), places.get(&id).copied());
            self.join(map, &id, MUTED);
        }
        for at in &loose.tasks {
            let id = self.task_id(*at);
            let slot = places.get(&id).copied();
            if slot.is_none() {
                self.left_out += 1;
                continue;
            }
            self.task(*at, map, slot);
            self.join(map, &id, MUTED);
        }
    }

    /// The card of a task that nobody works on. Without a slot, Ruvi finds
    /// room for it.
    fn task(&mut self, at: usize, map: &str, slot: Option<Slot>) {
        let id = self.task_id(at);
        let shown = self.map.nodes.len();
        let card = self.scene.plan.card(at);
        self.put(&id, Some(map), slot.or(Some(MIDDLE)), None, card);
        if let Some(node) = self.map.nodes.get_mut(shown) {
            if slot.is_none() {
                node["card"]["place"] = json!(null);
            }
            let status = self.scene.plan.rows()[at].status;
            self.on_board(&id, status, Some(at));
        }
    }

    /// The tasks that are on no team's map: those of no team, and the done
    /// ones.
    fn on_plan_map(&self, root: &Path) -> Vec<usize> {
        let areas = self.areas_of(root);
        let rows = self.scene.plan.rows();
        let mut tasks = self.free_tasks(root);
        tasks.retain(|at| {
            let of_team = areas.iter().any(|area| self.is_for(*at, area));
            !of_team || rows[*at].status == Status::Done
        });
        tasks
    }

    pub(super) fn has_plan_map(&self, root: &Path) -> bool {
        !self.on_plan_map(root).is_empty()
    }

    /// The card of the plan, on the project's map or in the middle of its own.
    pub(super) fn plan_card(
        &mut self,
        id: &str,
        map: Option<&str>,
        at: Option<Slot>,
        opens: Option<&str>,
    ) {
        let own = self.scene.own.unwrap_or(Path::new(""));
        let (rows, tasks) = (self.scene.plan.rows(), self.on_plan_map(own));
        let count = |status| {
            tasks
                .iter()
                .filter(|at| rows[**at].status == status)
                .count()
        };
        let mut lines = vec![tasks_bar(count(Status::Done), tasks.len())];
        let free = count(Status::Free);
        if free > 0 {
            lines.push(vec![span(&format!("{free} can start"), MUTED)]);
        }
        let review = count(Status::Review);
        if review > 0 {
            lines.push(vec![span(&need_you(review), WARN)]);
        }
        let card = Card {
            title: "Other tasks".to_owned(),
            label: "PLAN",
            border: FOLDER,
            style: ACCENT,
            status: None,
            waits: false,
            lines,
            actions: Vec::new(),
        };
        self.put(id, map, at, opens, card);
    }

    /// The map of the plan. A task goes after the ones it needs there, and
    /// Ruvi finds room for the others.
    pub(super) fn plan_map(&mut self, own: &Path) {
        let mut tasks = self.on_plan_map(own);
        if tasks.is_empty() {
            return;
        }
        let map = plan_map(own);
        self.plan_card(&map, Some(&map), Some(MIDDLE), None);
        let plan = self.scene.plan;
        let is_done = |at: &usize| plan.rows()[*at].status == Status::Done;
        // Without room for all, those that are done are the first to go.
        let room = self.room().saturating_sub(self.map.nodes.len());
        let mut left_out = tasks.len().saturating_sub(room);
        self.left_out += left_out;
        for at in (0..tasks.len()).rev() {
            if left_out > 0 && is_done(&tasks[at]) {
                tasks.remove(at);
                left_out -= 1;
            }
        }
        tasks.truncate(room);
        let here: BTreeSet<usize> = tasks.iter().copied().collect();
        let needs = |at: usize| plan.needs(at).filter(|need| here.contains(need));
        let needs: BTreeMap<_, BTreeSet<_>> =
            here.iter().map(|at| (*at, needs(*at).collect())).collect();
        let slots = places(&needs);
        for (at, needs) in &needs {
            let id = self.task_id(*at);
            self.task(*at, &map, slots.get(at).copied());
            if needs.is_empty() {
                self.join(&map, &id, MUTED);
            }
            for need in needs {
                self.join(&self.task_id(*need), &id, ACCENT);
            }
        }
    }

    /// Has the card `id`, the last one put, on the board and the timeline.
    pub(super) fn on_board(&mut self, id: &str, status: Status, task: Option<usize>) {
        let last = self.map.nodes.len().saturating_sub(1);
        // One without room is on no map.
        if self.map.nodes.last().is_some_and(|node| node["id"] == id) {
            self.works.push(Work {
                node: last,
                status,
                task,
            });
        }
    }

    /// The same for a goal. One of several teams has several cards, and only
    /// the first is a piece of work.
    pub(super) fn goal_on_board(&mut self, id: &str, goal: &Goal) {
        let is_first = self.boarded.insert(goal.id.clone());
        if is_first && self.scene.own == Some(&*goal.repo_root) {
            let plan = self.plan_of(&goal.repo_root);
            let task = plan.and_then(|plan| plan.place(goal.plan_task.as_deref()?));
            self.on_board(id, goal_status(goal), task);
        }
    }

    /// Gives each piece of work its column, its stage and what comes before
    /// it, and marks the work that is not in the plan.
    pub(super) fn set_views(&mut self) {
        let plan = self.scene.plan;
        let mut cards: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for work in &self.works {
            if let (Some(task), Some(id)) = (work.task, self.map.nodes[work.node]["id"].as_str()) {
                cards.entry(task).or_default().push(id.to_owned());
            }
        }
        self.map.keeps.free = self.free_to_take();
        for Work { node, status, task } in std::mem::take(&mut self.works) {
            self.offer_keep(node, task);
            let node = &mut self.map.nodes[node];
            node["group"] = json!(status.column());
            node["card"]["stage"] = json!(status.stage());
            let kind = node["card"]["label"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let Some(task) = task else {
                if !plan.rows().is_empty() {
                    let label = format!("{NEW_WORK} {kind}");
                    node["card"]["label"] = json!(label.trim_end());
                } else if let Some(actions) = node["actions"].as_array_mut() {
                    // Without a plan everything would be new, and the board
                    // has no other card that offers one.
                    actions.push(copy_tasks(self.scene.keys));
                }
                continue;
            };
            let after = plan.needs(task).filter_map(|need| cards.get(&need));
            let after: Vec<_> = after.flatten().take(MAX_AFTER).collect();
            node["card"]["after"] = json!(after);
            if let Some(number) = &plan.rows()[task].task.number {
                let label = format!("{kind} {number}");
                node["card"]["label"] = json!(cut_chars(label.trim_start(), MAX_LABEL));
            }
            if let Some(adr) = &plan.rows()[task].task.adr
                && let Some(who) = node
                    .pointer_mut("/card/lines/0")
                    .and_then(Value::as_array_mut)
            {
                let mut adr = span(&format!("ADR {adr}"), MUTED);
                adr["right"] = json!(true);
                who.push(adr);
            }
            let id = node["id"].as_str().unwrap_or_default().to_owned();
            self.map.tasks.insert(id, plan.text(task));
            let read = action(READ_TASK, "read its task whole", "");
            if let Some(actions) = node["actions"].as_array_mut()
                && !actions.iter().any(|action| action["id"] == READ_TASK)
            {
                actions.push(read);
            }
        }
    }
}

#[cfg(test)]
#[path = "team_map_plan_tests.rs"]
mod tests;
