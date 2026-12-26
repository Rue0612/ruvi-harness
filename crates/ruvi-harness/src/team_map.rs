//! The map of teams (harness decision `0039`): the project in the middle of
//! its teams, a team in the middle of its goals, and a goal in the middle of
//! its agents. Ruvi gets every map at once and moves between them.
//!
//! A card's id and place are the same for as long as it exists, a draft's
//! agents too: each is born where its draft was.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use ruvi_harnessd::config::KeysConfig;
use serde_json::{Value, json};

use crate::agents_map_cards::{
    Cards, DEFAULT, MUTED, OnMap, agent_card, card_id, project_name, span,
};
use crate::outcome::Agent;
use crate::team_list::{Area, Goal, OnTeam, Task, Teams, in_area, uses};
use crate::team_map_cards::{
    ACCENT, ALL_TEAMS, Card, MAX_LINES, On, action, goal_card, project_card, small_goal_card,
    team_card,
};
use crate::team_places::{Places, Slot, between, number_of, slot, team_near, unnumbered};

/// Most cards over all the maps: Ruvi refuses more (`:help plugin-api`).
const MAX_CARDS: usize = 512;
/// The middle of a map.
const MIDDLE: Slot = (0, 0);

/// The numbers of the places that the cards of a project's map took, for the
/// daemon to keep: each is picked once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Born {
    pub root: PathBuf,
    /// By the team's id.
    pub teams: BTreeMap<String, u32>,
    /// By the goal's id.
    pub goals: BTreeMap<String, u32>,
}

/// What the map is drawn from.
pub struct Scene<'a> {
    /// Every running agent. One that this Ruvi waits for says so.
    pub agents: &'a [OnMap],
    pub teams: &'a Teams,
    /// What each agent needs from the user in this Ruvi.
    pub needs: &'a HashMap<Agent, String>,
    /// This Ruvi's project.
    pub own: Option<&'a Path>,
    pub keys: &'a KeysConfig,
    /// The action that starts an agent, which every card has.
    pub new: &'a Value,
}

/// The map of teams. `places` has where each card is since the last time.
pub fn cards(scene: &Scene<'_>, places: &mut Places) -> Cards {
    let mut roots: BTreeSet<&Path> = scene.agents.iter().map(|a| &*a.repo_root).collect();
    roots.extend(scene.teams.goals.iter().map(|goal| &*goal.repo_root));
    // An idle project of another Ruvi is not on this map.
    let own = scene.own.or_else(|| roots.first().copied());
    let own = own.unwrap_or(Path::new(""));
    roots.remove(own);
    let mut drawing = Drawing {
        scene,
        places,
        left_out: 0,
        map: Cards {
            nodes: Vec::new(),
            edges: Vec::new(),
            summary: Vec::new(),
            first: None,
            agents: HashMap::new(),
            teams: HashMap::new(),
            placed: true,
            born: Vec::new(),
        },
    };
    let others: Vec<_> = roots.into_iter().collect();
    drawing.project(own, None, &others);
    for root in others {
        let map = card_id("P", root);
        drawing.project(root, Some(&map), &[]);
    }
    drawing.finish(own)
}

struct Drawing<'a, 'p> {
    scene: &'a Scene<'a>,
    places: &'p mut Places,
    left_out: usize,
    map: Cards,
}

/// The id of a goal's card on the map called `map`.
fn goal_id(map: Option<&str>, goal: &Goal) -> String {
    card_id("g", &Path::new(map.unwrap_or_default()).join(&goal.id))
}

/// The name of a goal's own map, when it has one: a goal with a single task
/// opens its agent's chat instead.
fn goal_map(goal: &Goal) -> Option<String> {
    (goal.tasks.len() > 1).then(|| card_id("G", Path::new(&goal.id)))
}

/// The id of a team's card on the project's map.
fn team_id(area: &Area) -> String {
    card_id("t", &area.repo_root.join(&area.id))
}

/// The name of a team's own map.
fn team_map(area: &Area) -> String {
    card_id("T", &area.repo_root.join(&area.id))
}

/// The style of the line to a goal or a team: bright while someone works.
const fn link(busy: bool) -> &'static str {
    if busy { ACCENT } else { DEFAULT }
}

/// Whether the line to `goal` is bright.
fn is_busy(goal: &Goal) -> bool {
    goal.needs() > 0 || goal.working().next().is_some()
}

impl<'a> Drawing<'a, '_> {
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

    fn put(
        &mut self,
        id: &str,
        map: Option<&str>,
        at: Option<Slot>,
        opens: Option<&str>,
        mut card: Card,
    ) {
        let Some(at) = at.filter(|_| self.map.nodes.len() < MAX_CARDS) else {
            self.left_out += 1;
            return;
        };
        card.actions.push(self.scene.new.clone());
        self.map.nodes.push(card.node(id, map, at, opens));
    }

    fn join(&mut self, from: &str, to: &str, style: &str) {
        self.map
            .edges
            .push(json!({ "from": from, "to": to, "style": style }));
    }

    /// The card of a project with what is in it now.
    fn about(&self, root: &Path) -> Card {
        let goals = self.goals_of(root);
        let agents = self.scene.agents.iter().filter(|a| a.repo_root == root);
        project_card(
            &project_name(root),
            &goals,
            agents.count(),
            self.needs(root),
        )
    }

    /// How many things of a project wait for the user.
    fn needs(&self, root: &Path) -> usize {
        let goals: usize = self.goals_of(root).iter().map(|goal| goal.needs()).sum();
        let alone = self.alone_in(root);
        goals + alone.iter().filter(|agent| agent.waits()).count()
    }

    /// The map of a project, and those of its teams and goals. `others` are
    /// projects beside it.
    fn project(&mut self, root: &Path, map: Option<&str>, others: &[&Path]) {
        let hub = card_id("p", root);
        let areas = self.areas_of(root);
        let goals = self.goals_of(root);
        let alone = self.alone_in(root);
        let here: Vec<&Goal> = goals
            .iter()
            .copied()
            .filter(|g| g.areas.len() != 1)
            .collect();
        let agent_id = |agent: &OnMap| card_id("a", &agent.worktree);
        let other_id = |root: &Path| card_id("o", root);

        // The cards without a number stay where they are too.
        let rest: Vec<String> = alone
            .iter()
            .map(|agent| agent_id(agent))
            .chain(others.iter().map(|root| other_id(root)))
            .collect();
        let held = rest.iter().filter_map(|id| self.places.of(id)).collect();
        let teams = self.team_places(&areas, &goals, &here, map, held);
        let mut wanted: Vec<_> = areas
            .iter()
            .filter_map(|area| Some((team_id(area), vec![*teams.get(area.id.as_str())?])))
            .collect();
        let fixed: Vec<_> = teams.values().copied().chain([MIDDLE]).collect();
        // In the daemon's order, so that after Ruvi starts again the goals
        // take their places in the same turn.
        let mut in_order = here.clone();
        in_order.sort_by_key(|goal| goal.place);
        wanted.extend(in_order.iter().map(|goal| {
            let id = goal_id(map, goal);
            if let Some(at) = goal.place.filter(|_| goal.chosen).map(slot) {
                // The daemon's place wins over the one this Ruvi had.
                self.places.put(id.clone(), at);
                return (id, vec![at]);
            }
            let teams: Vec<_> = areas
                .iter()
                .filter(|area| uses(goal, &area.id))
                .filter_map(|area| teams.get(area.id.as_str()).copied())
                .collect();
            let numbered = if teams.is_empty() {
                goal.place.map(slot).into_iter().collect()
            } else {
                between(&teams, &fixed)
            };
            (id, numbered)
        }));
        wanted.extend(rest.into_iter().map(|id| (id, unnumbered().collect())));
        let places = self.places.give(&wanted);
        let at = |id: &str| places.get(id).copied();
        let teams_born = areas.iter().filter(|area| !area.chosen).filter_map(|area| {
            let number = number_of(at(&team_id(area))?)?;
            Some((area.id.clone(), number))
        });
        let goals_born = here.iter().filter(|goal| !goal.chosen).filter_map(|goal| {
            let number = number_of(at(&goal_id(map, goal))?)?;
            Some((goal.id.clone(), number))
        });
        let born = Born {
            root: root.to_path_buf(),
            teams: teams_born.collect(),
            goals: goals_born.collect(),
        };
        if !(born.teams.is_empty() && born.goals.is_empty()) {
            self.map.born.push(born);
        }

        self.hub(&hub, root, map);
        for area in &areas {
            let id = team_id(area);
            let goals = in_area(&goals, &area.id);
            // An idle team leaves the map. Its place stays its own.
            if goals.is_empty() {
                continue;
            }
            let card = team_card(area, &goals, On::Beside);
            self.put(&id, map, at(&id), Some(&team_map(area)), card);
            // Thick lines are only for a goal and its teams.
            self.join(&hub, &id, MUTED);
        }
        for goal in here {
            let id = goal_id(map, goal);
            self.goal(&id, goal, map, None, at(&id));
            if goal.areas.is_empty() {
                self.join(&hub, &id, link(is_busy(goal)));
            }
            for area in areas.iter().filter(|a| uses(goal, &a.id)) {
                self.join(&id, &team_id(area), link(is_busy(goal)));
            }
        }
        for agent in alone {
            let id = agent_id(agent);
            self.lone(&id, agent, map, at(&id));
            self.join(&hub, &id, MUTED);
        }
        for other in others {
            let (id, opens) = (other_id(other), card_id("P", other));
            self.put(&id, map, at(&id), Some(&opens), self.about(other));
            self.join(&hub, &id, MUTED);
        }
        for area in &areas {
            self.team(area, &goals, &areas);
        }
        for goal in goals {
            self.inside(goal, &areas);
        }
    }

    /// Where each team of a project's map is: where the daemon says, else
    /// where this Ruvi shows it, else, once it has a goal, near the teams it
    /// shares goals with. A team that never had one has no place.
    fn team_places<'b>(
        &mut self,
        areas: &[&'b Area],
        goals: &[&Goal],
        here: &[&Goal],
        map: Option<&str>,
        mut taken: BTreeSet<Slot>,
    ) -> BTreeMap<&'b str, Slot> {
        let mut teams = BTreeMap::new();
        for &area in areas.iter().filter(|area| area.chosen) {
            self.places.put(team_id(area), slot(area.place));
            teams.insert(area.id.as_str(), slot(area.place));
        }
        let goal_at = |goal: &&Goal| {
            let chosen = goal.place.filter(|_| goal.chosen).map(slot);
            chosen.or_else(|| self.places.of(&goal_id(map, goal)))
        };
        taken.extend(here.iter().filter_map(goal_at));
        taken.extend(teams.values());
        let busy = |area: &Area| goals.iter().any(|goal| uses(goal, &area.id));
        let mut new: Vec<&Area> = areas.iter().copied().filter(|a| !a.chosen).collect();
        new.sort_by_key(|area| area.place);
        // Those this Ruvi shows already keep their places.
        new.retain(|area| {
            let held = self.places.of(&team_id(area)).filter(|_| busy(area));
            let Some(at) = held.filter(|at| taken.insert(*at)) else {
                return true;
            };
            teams.insert(area.id.as_str(), at);
            false
        });
        for area in new {
            if !busy(area) {
                self.places.forget(&team_id(area));
                continue;
            }
            let theirs = goals.iter().filter(|goal| uses(goal, &area.id));
            let mates: Vec<Slot> = theirs
                .flat_map(|goal| &goal.areas)
                .filter_map(|used| teams.get(used.id.as_str()).copied())
                .collect();
            if let Some(at) = team_near(&mates, &taken) {
                taken.insert(at);
                self.places.put(team_id(area), at);
                teams.insert(area.id.as_str(), at);
            }
        }
        teams
    }

    /// The card in the middle of a project's map. Only this Ruvi's project
    /// can list all its teams, which `:Harness teams` does.
    fn hub(&mut self, id: &str, root: &Path, map: Option<&str>) {
        let shown = self.map.nodes.len();
        self.put(id, map, Some(MIDDLE), None, self.about(root));
        if self.scene.own != Some(root) {
            return;
        }
        let key = &self.scene.keys.all_teams;
        let node = self.map.nodes.get_mut(shown);
        // After the others, so that `<CR>` stays what it was.
        if let Some(actions) = node.and_then(|node| node["actions"].as_array_mut()) {
            actions.push(action(ALL_TEAMS, "all teams", key));
        }
    }

    /// An agent of no team, with the card it always had.
    fn lone(&mut self, id: &str, agent: &OnMap, map: Option<&str>, at: Option<Slot>) {
        let Some((column, row)) = at.filter(|_| self.map.nodes.len() < MAX_CARDS) else {
            self.left_out += 1;
            return;
        };
        let mut node = agent_card(id, agent, self.scene.new, self.scene.keys);
        node["card"]["map"] = json!(map);
        node["card"]["place"] = json!({ "column": column, "row": row });
        self.map.nodes.push(node);
        self.map.agents.insert(id.to_owned(), agent.clone());
    }

    /// The card of a goal beside its team or its project.
    fn goal(
        &mut self,
        id: &str,
        goal: &Goal,
        map: Option<&str>,
        area: Option<&str>,
        at: Option<Slot>,
    ) {
        let (keys, opens) = (self.scene.keys, goal_map(goal));
        let only = goal.tasks.first().filter(|_| opens.is_none());
        let card = if let Some(task) = only {
            let agent = self.agent_of(goal, task);
            small_goal_card(goal, task, agent, self.owed(task, goal), keys)
        } else {
            let mut card = goal_card(goal, area, false, keys);
            if area.is_none() && goal.areas.len() > 1 {
                self.name_teams(&mut card, goal);
            }
            card
        };
        self.put(id, map, at, opens.as_deref(), card);
        self.remember(id, goal, only);
    }

    /// Says which teams a goal is of: not all of its lines are drawn.
    fn name_teams(&self, card: &mut Card, goal: &Goal) {
        let areas = self.areas_of(&goal.repo_root);
        let theirs = areas.iter().filter(|area| uses(goal, &area.id));
        let names: Vec<_> = theirs.map(|area| area.name.as_str()).collect();
        card.lines.pop_if(|line| line.is_empty());
        // The last one says the least.
        card.lines.truncate(MAX_LINES - 1);
        card.lines.push(vec![span(&names.join(" + "), MUTED)]);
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

#[path = "team_map_inside.rs"]
mod inside;

#[path = "team_map_end.rs"]
mod end;

#[cfg(test)]
#[path = "team_map_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "team_map_rules_tests.rs"]
mod rules;
