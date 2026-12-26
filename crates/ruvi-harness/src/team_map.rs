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
use crate::team_list::{Area, Draft, Goal, Task, Teams, in_area, uses};
use crate::team_map_cards::{
    ACCENT, ALL_TEAMS, Card, On, action, goal_card, project_card, small_goal_card, team_card,
};
use crate::team_places::{Places, Slot, between, number_of, slot, team_slot, unnumbered};

/// Most cards over all the maps: Ruvi refuses more (`:help plugin-api`).
const MAX_CARDS: usize = 512;
/// The middle of a map.
const MIDDLE: Slot = (0, 0);

/// The numbers of the places that the goals of a project's map took, for the
/// daemon to keep: each is picked once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Born {
    pub root: PathBuf,
    /// By the goal's id.
    pub goals: BTreeMap<String, u32>,
}

/// What a card of a team is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnTeam {
    /// The project.
    pub root: PathBuf,
    /// The goal's id.
    pub goal: String,
    /// What the goal is called.
    pub name: String,
    /// The task, on the card of an agent.
    pub task: Option<Task>,
    /// What an answer to its plan names, while that waits for one.
    pub draft: Option<Draft>,
    /// How many pages of the plan the user did not read.
    pub unread: usize,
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
        let here: Vec<_> = goals.iter().filter(|g| g.areas.len() != 1).collect();
        let team_id = |area: &Area| card_id("t", &area.repo_root.join(&area.id));
        let agent_id = |agent: &OnMap| card_id("a", &agent.worktree);
        let other_id = |root: &Path| card_id("o", root);

        let mut wanted: Vec<_> = areas
            .iter()
            .map(|area| (team_id(area), vec![team_slot(area.place)]))
            .collect();
        let teams_at = areas.iter().map(|area| team_slot(area.place));
        let fixed: Vec<_> = teams_at.chain([MIDDLE]).collect();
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
                .map(|area| team_slot(area.place))
                .collect();
            let numbered = if teams.is_empty() {
                goal.place.map(slot).into_iter().collect()
            } else {
                between(&teams, &fixed)
            };
            (id, numbered)
        }));
        let rest = alone.iter().map(|agent| agent_id(agent));
        let rest = rest.chain(others.iter().map(|root| other_id(root)));
        wanted.extend(rest.map(|id| (id, unnumbered().collect())));
        let places = self.places.give(&wanted);
        let at = |id: &str| places.get(id).copied();
        let goals_born: BTreeMap<_, _> = here
            .iter()
            .filter(|goal| !goal.chosen)
            .filter_map(|goal| {
                let number = number_of(at(&goal_id(map, goal))?)?;
                Some((goal.id.clone(), number))
            })
            .collect();
        if !goals_born.is_empty() {
            self.map.born.push(Born {
                root: root.to_path_buf(),
                goals: goals_born,
            });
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
        let mut node = agent_card(id, agent, self.scene.new);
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
        card.lines.push(vec![span(&names.join(" + "), MUTED)]);
    }

    fn remember(&mut self, id: &str, goal: &Goal, task: Option<&Task>) {
        let about = OnTeam {
            root: goal.repo_root.clone(),
            goal: goal.id.clone(),
            name: goal.name.clone(),
            task: task.cloned(),
            draft: goal.draft.clone(),
            unread: goal.unread(),
        };
        self.map.teams.insert(id.to_owned(), about);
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
