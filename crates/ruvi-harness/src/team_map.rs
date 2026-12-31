//! The cards of the project's tab (harness decision `0136`): the project is an
//! open folder with its teams, and each team one with its goals as lines over
//! their agents. Ruvi gets every folder at once and moves between them.
//!
//! A card's id is the same for as long as it exists, and its order too.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use ruvi_harnessd::config::KeysConfig;
use serde_json::{Value, json};

use crate::agents_map_cards::{Cards, MUTED, OnMap, agent_card, card_id, project_name, span};
use crate::outcome::Agent;
use crate::roadmap_cards::{Plan, Status};
use crate::roadmap_keep::Keeps;
use crate::team_list::{Area, Goal, GoalState, OnTeam, Task, Teams, in_area, uses};
use crate::team_map_cards::{
    ALL_TEAMS, Card, OPEN_FOLDER, Spot, TALK, action, copy_tasks, goal_card, heading, project_card,
    team_card,
};
use crate::team_map_tasks::{steps, task_card};
use crate::team_places::slot;

/// Most cards over all the maps: Ruvi refuses more (`:help plugin-api`).
const MAX_CARDS: usize = 512;
/// The line over the agents that work on no goal.
const NO_GOAL: &str = "No goal";

/// What the map is drawn from.
pub struct Scene<'a> {
    /// Every running agent. One that this Ruvi waits for says so.
    pub agents: &'a [OnMap],
    pub teams: &'a Teams,
    /// The plan of this Ruvi's project.
    pub plan: &'a Plan,
    /// The projects of the other Ruvis, which only they change.
    pub elsewhere: &'a BTreeSet<PathBuf>,
    /// What each agent needs from the user in this Ruvi.
    pub needs: &'a HashMap<Agent, String>,
    /// This Ruvi's project.
    pub own: Option<&'a Path>,
    pub keys: &'a KeysConfig,
    /// The action that starts an agent, which every card has.
    pub new: &'a Value,
}

/// The cards of the tab.
pub fn cards(scene: &Scene<'_>) -> Cards {
    let mut roots: BTreeSet<&Path> = scene.agents.iter().map(|a| &*a.repo_root).collect();
    roots.extend(scene.teams.goals.iter().map(|goal| &*goal.repo_root));
    roots.extend(scene.elsewhere.iter().map(PathBuf::as_path));
    let own = scene.own.or_else(|| roots.first().copied());
    let own = own.unwrap_or(Path::new(""));
    roots.remove(own);
    let mut drawing = Drawing {
        scene,
        left_out: 0,
        worked: BTreeSet::new(),
        works: Vec::new(),
        versions: Versions::default(),
        boarded: BTreeSet::new(),
        map: Cards {
            nodes: Vec::new(),
            edges: Vec::new(),
            summary: Vec::new(),
            first: None,
            agents: HashMap::new(),
            elsewhere: HashMap::new(),
            teams: HashMap::new(),
            tasks: HashMap::new(),
            steps: HashMap::new(),
            keeps: Keeps::default(),
            folders: Vec::new(),
            decisions: HashMap::new(),
            scopes: HashMap::new(),
        },
    };
    drawing.find_workers(own);
    drawing.find_versions(own);
    let others: Vec<_> = roots.into_iter().collect();
    // Alone, the project is the whole tab.
    let map = (!others.is_empty()).then(|| project_map(own));
    if map.is_some() {
        drawing.projects(own, &others);
    }
    drawing.project(own, map.as_deref());
    for root in others {
        drawing.project(root, Some(&project_map(root)));
    }
    drawing.plan_map(own);
    drawing.finish(own, map.as_deref())
}

struct Drawing<'a> {
    scene: &'a Scene<'a>,
    left_out: usize,
    /// The tasks of the plan that an agent or a team works on, by place.
    worked: BTreeSet<usize>,
    /// The cards of the board and the timeline.
    works: Vec<Work>,
    /// The folders of the timeline.
    versions: Versions<'a>,
    /// The goals that have a card already, by id: one of several teams has
    /// several, and only the first is on the board or waits.
    boarded: BTreeSet<String>,
    map: Cards,
}

/// The id of a goal's line in the folder called `map`.
fn goal_id(map: Option<&str>, goal: &Goal) -> String {
    card_id("g", &Path::new(map.unwrap_or_default()).join(&goal.id))
}

/// The id of a project's open folder.
fn project_id(root: &Path) -> String {
    card_id("p", root)
}

/// The name of a project's own map, when it is not the whole tab.
fn project_map(root: &Path) -> String {
    card_id("P", root)
}

/// The name of a team's own map, and the id of its open folder.
pub fn team_map(area: &Area) -> String {
    card_id("T", &area.repo_root.join(&area.id))
}

/// The id of a team's closed folder.
pub fn team_id(area: &Area) -> String {
    card_id("t", &area.repo_root.join(&area.id))
}

impl<'a> Drawing<'a> {
    fn goals_of(&self, root: &Path) -> Vec<&'a Goal> {
        let goals = self.scene.teams.goals.iter();
        goals.filter(|goal| goal.repo_root == root).collect()
    }

    fn areas_of(&self, root: &Path) -> Vec<&'a Area> {
        let areas = self.scene.teams.areas.iter();
        areas.filter(|area| area.repo_root == root).collect()
    }

    /// The running agents of a project that work on no goal.
    fn alone_in(&self, root: &Path) -> Vec<&'a OnMap> {
        let goals = self.goals_of(root);
        let in_team = |id: &str| {
            let tasks = goals.iter().flat_map(|goal| &goal.tasks);
            tasks.into_iter().any(|t| t.agent.as_deref() == Some(id))
        };
        let agents = self.scene.agents.iter();
        agents
            .filter(|a| a.repo_root == root && !in_team(&a.id))
            .collect()
    }

    /// Puts `card` at `spot`, with the action `new`. `false` without room.
    fn put(&mut self, id: &str, spot: Spot<'_>, mut card: Card, new: Option<&Value>) -> bool {
        if !self.has_room() {
            return false;
        }
        card.actions.extend(new.cloned());
        self.map.nodes.push(card.node(id, spot));
        true
    }

    /// Whether one more card fits. When not, it is counted as left out.
    fn has_room(&mut self) -> bool {
        let fits = self.map.nodes.len() < self.room();
        self.left_out += usize::from(!fits);
        fits
    }

    /// What starts an agent, on the cards of `root`: only in the project of
    /// this Ruvi.
    fn new_in(&self, root: &Path) -> Option<&'a Value> {
        (!self.scene.elsewhere.contains(root)).then_some(self.scene.new)
    }

    /// The card of a project with what is in it now.
    fn about(&self, root: &Path) -> Card {
        let goals = self.goals_of(root);
        let agents = self.scene.agents.iter().filter(|a| a.repo_root == root);
        let plan = self.plan_of(root);
        project_card(
            &project_name(root),
            &goals,
            plan,
            agents.count(),
            self.needs(root),
        )
    }

    /// How many things of a project wait for the user.
    fn needs(&self, root: &Path) -> usize {
        let goals: usize = self.goals_of(root).iter().map(|goal| goal.needs()).sum();
        let alone = self.alone_in(root);
        let alone = alone.iter().filter(|agent| agent.waits()).count();
        let tasks = self.free_tasks(root).into_iter();
        let review = |at: &usize| self.scene.plan.rows()[*at].status == Status::Review;
        goals + alone + tasks.filter(review).count()
    }

    /// This Ruvi's project among the `others`, each a closed folder.
    fn projects(&mut self, own: &Path, others: &[&Path]) {
        let closed = |root: &Path| card_id("o", root);
        let beside = others
            .iter()
            .copied()
            .zip((1..).map(|number| Some(slot(number))));
        for (root, place) in std::iter::once((own, Some((0, 0)))).chain(beside) {
            let (id, map, new) = (closed(root), project_map(root), self.new_in(root));
            if new.is_none() {
                self.map.elsewhere.insert(root.to_path_buf(), id.clone());
            }
            let spot = Spot {
                place,
                opens: Some(&map),
                ..Spot::default()
            };
            if self.put(&id, spot, self.about(root), new) && root != own {
                let line = json!({ "from": closed(own), "to": id, "style": MUTED });
                self.map.edges.push(line);
            }
        }
    }

    /// The folder of a project, and those of its teams. Only this Ruvi's
    /// project can list all its teams, which `:Harness teams` does.
    fn project(&mut self, root: &Path, map: Option<&str>) {
        let on = Spot {
            map,
            ..Spot::default()
        };
        let mut folder = self.about(root);
        folder.border = OPEN_FOLDER;
        folder.status = self.plan_of(root).map(|plan| {
            let done = plan.count(Status::Done);
            span(&format!("{done} of {} tasks", plan.rows().len()), MUTED)
        });
        folder.actions.extend(self.new_in(root).cloned());
        if self.scene.own == Some(root) {
            // After the others, so that `<CR>` stays what it was.
            let all = action(ALL_TEAMS, "all teams", &self.scene.keys.all_teams);
            folder.actions.extend([all, copy_tasks(self.scene.keys)]);
        }
        self.put(&project_id(root), on, folder, None);

        let (areas, goals) = (self.areas_of(root), self.goals_of(root));
        let busy: Vec<&Area> = areas
            .iter()
            .copied()
            .filter(|area| !(in_area(&goals, &area.id).is_empty() && self.loose(area).is_empty()))
            .collect();
        for area in &busy {
            let opens = team_map(area);
            let spot = Spot {
                opens: Some(&opens),
                ..on
            };
            let theirs = in_area(&goals, &area.id);
            let card = team_card(area, &theirs, &self.loose(area).counts());
            self.put(&team_id(area), spot, card, self.new_in(root));
        }
        let mut here = goals.clone();
        here.retain(|goal| areas.iter().all(|area| !uses(goal, &area.id)));
        self.inside(map, None, &here, &self.no_team(root));
        if self.has_plan_map(root) {
            let opens = plan_map(root);
            let spot = Spot {
                opens: Some(&opens),
                ..on
            };
            self.plan_card(&plan_id(root), spot);
        }
        for area in busy {
            self.team(area, &in_area(&goals, &area.id));
        }
    }

    /// The folder of a team, with its `goals`.
    fn team(&mut self, area: &Area, goals: &[&Goal]) {
        let (map, loose) = (team_map(area), self.loose(area));
        let on = Spot {
            map: Some(&map),
            ..Spot::default()
        };
        let mut folder = team_card(area, goals, &loose.counts());
        folder.border = OPEN_FOLDER;
        folder.status = None;
        self.put(&map, on, folder, self.new_in(&area.repo_root));
        self.inside(Some(&map), Some(area), goals, &loose);
    }

    /// What stands in a folder: its goals, each a line over its agents, then
    /// what is `loose`, and the plans that wait for a yes at the end.
    fn inside(
        &mut self,
        map: Option<&str>,
        area: Option<&Area>,
        goals: &[&Goal],
        loose: &Loose<'_>,
    ) {
        let is_draft = |goal: &&&Goal| goal.state == GoalState::Draft;
        let mut any = false;
        for goal in goals.iter().filter(|goal| !is_draft(goal)) {
            self.goal(goal, map, area);
            any = true;
        }
        let line = any && !loose.agents.is_empty();
        let line = line.then(|| self.line("n", NO_GOAL, map)).flatten();
        for agent in &loose.agents {
            self.lone(agent, map, line.as_deref());
            any = true;
        }
        let line = any && !loose.tasks.is_empty();
        let line = line.then(|| self.line("l", OTHER_TASKS, map)).flatten();
        for at in &loose.tasks {
            self.task(*at, map, line.as_deref());
        }
        for goal in goals.iter().filter(is_draft) {
            self.goal(goal, map, area);
        }
    }

    /// Puts a line over the next cards: its id, when it has room.
    fn line(&mut self, kind: &str, title: &str, map: Option<&str>) -> Option<String> {
        let id = card_id(kind, Path::new(map.unwrap_or_default()));
        let on = Spot {
            map,
            ..Spot::default()
        };
        self.put(&id, on, heading(title), None).then_some(id)
    }

    /// An agent that works on no goal, with the card it always had.
    fn lone(&mut self, agent: &OnMap, map: Option<&str>, under: Option<&str>) {
        let id = agent.card_id();
        // Ruvi refuses a map with a card that is there twice.
        if self.map.agents.contains_key(&id) {
            self.left_out += 1;
            return;
        }
        if !self.has_room() {
            return;
        }
        let new = self.new_in(&agent.repo_root);
        let task = self.task_of(agent);
        let name = task.map(|at| self.scene.plan.rows()[at].task.name.as_str());
        let mut node = agent_card(&id, agent, name, new, self.scene.keys);
        node["card"]["map"] = json!(map);
        node["card"]["under"] = json!(under);
        self.map.nodes.push(node);
        self.map.agents.insert(id.clone(), agent.clone());
        if self.scene.own == Some(&*agent.repo_root) && !agent.elsewhere {
            self.on_board(&id, self.status_of(agent, task), task);
        }
    }

    /// The line of a goal in the folder of `area` or of its project, with its
    /// agents there under it.
    fn goal(&mut self, goal: &Goal, map: Option<&str>, area: Option<&Area>) {
        let (id, keys) = (goal_id(map, goal), self.scene.keys);
        let areas = self.areas_of(&goal.repo_root);
        let mut theirs = areas.iter().filter(|area| uses(goal, &area.id));
        let is_other = |other: &&&Area| area.is_some_and(|area| area.id != other.id);
        let also = theirs.clone().filter(is_other);
        let also: Vec<&str> = also.map(|area| area.name.as_str()).collect();
        // A task of no team here is with the goal's first one.
        let first = theirs.next().map(|area| &area.id);
        let team_of = |task: &Task| {
            let its = task.area.as_ref();
            let its = its.filter(|id| areas.iter().any(|a| a.id == **id) && uses(goal, id));
            its.or(first).cloned()
        };

        let is_first = self.boarded.insert(goal.id.clone());
        let mut card = goal_card(goal, area.map(|area| &*area.id), &also, keys);
        card.waits = is_first && goal.state == GoalState::Draft;
        let new = self.new_in(&goal.repo_root);
        // The chat of another project is in its own Ruvi.
        if new.is_some() && goal.state != GoalState::Draft {
            card.actions.insert(0, action(TALK, "Talk about it", ""));
        }
        // From the board, `<CR>` goes to it among its agents.
        let spot = Spot {
            map,
            opens: map,
            ..Spot::default()
        };
        if !self.put(&id, spot, card, new) {
            return;
        }
        self.remember(&id, goal, None);
        let who = |task: &Task| (self.agent_of(goal, task), self.owed(task, goal));
        self.map.steps.insert(id.clone(), steps(goal, who));
        if is_first {
            self.goal_on_board(&id, goal);
        }
        let own = area.map(|area| area.id.clone());
        let active = goal.tasks.iter().filter(|task| task.is_active());
        for task in active.filter(|task| own.is_none() || team_of(task) == own) {
            let agent = self.agent_of(goal, task);
            let card = task_card(goal, task, agent, self.owed(task, goal), keys);
            let its = card_id("w", &Path::new(&goal.id).join(&task.id));
            let spot = Spot {
                map,
                under: Some(&id),
                ..Spot::default()
            };
            if self.put(&its, spot, card, new) {
                self.remember(&its, goal, Some(task));
            }
        }
    }

    fn remember(&mut self, id: &str, goal: &Goal, task: Option<&Task>) {
        self.map.teams.insert(id.to_owned(), OnTeam::of(goal, task));
    }

    /// The agent of `task`, when it runs.
    fn agent_of(&self, goal: &Goal, task: &Task) -> Option<&'a OnMap> {
        let id = task.agent.as_deref()?;
        let mut agents = self.scene.agents.iter();
        agents.find(|agent| agent.id == id && agent.repo_root == goal.repo_root)
    }

    /// What the agent of `task` needs from the user in this Ruvi.
    fn owed(&self, task: &Task, goal: &Goal) -> Option<&'a str> {
        let agent = (goal.repo_root.clone(), task.agent.clone()?);
        self.scene.needs.get(&agent).map(String::as_str)
    }
}

#[path = "team_map_end.rs"]
mod end;

#[path = "team_map_folders.rs"]
mod folders;
use folders::Versions;
#[path = "team_map_keep.rs"]
mod keep;
#[path = "team_map_plan.rs"]
mod plan;
use plan::{Loose, OTHER_TASKS, Work, plan_id, plan_map};

#[cfg(test)]
#[path = "team_map_steer_tests.rs"]
mod steer_tests;
#[cfg(test)]
#[path = "team_map_tests.rs"]
mod tests;
