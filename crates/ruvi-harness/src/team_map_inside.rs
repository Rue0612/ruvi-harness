//! The maps inside the project's: of a team and of a goal.

use std::collections::BTreeMap;
use std::path::Path;

use super::{
    Drawing, MIDDLE, goal_id, goal_map, is_busy, link, plan_id, plan_map, team_id, team_map,
};
use crate::agents_map_cards::{MUTED, OK, card_id};
use crate::team_list::{Area, Goal, Gone, Task, TaskState, in_area, uses};
use crate::team_map_cards::{On, goal_card, team_card, working_in};
use crate::team_map_drafts::gone_card;
use crate::team_map_tasks::task_card;
use crate::team_places::{Slot, beyond, numbered, side_slots, slot, team_slots};

impl Drawing<'_, '_> {
    /// The teams with something to do, beside the project's card `hub`.
    pub(super) fn teams(
        &mut self,
        hub: &str,
        map: Option<&str>,
        areas: &[&Area],
        goals: &[&Goal],
        places: &BTreeMap<String, Slot>,
    ) {
        for area in areas {
            let id = team_id(area);
            let goals = in_area(goals, &area.id);
            let loose = self.loose(area);
            // An idle team leaves the map. Its place stays its own.
            if goals.is_empty() && loose.is_empty() {
                continue;
            }
            let card = team_card(area, &goals, &loose.counts(), On::Beside);
            self.put(
                &id,
                map,
                places.get(&id).copied(),
                Some(&team_map(area)),
                card,
            );
            // Thick lines are only for a goal and its teams.
            self.join(hub, &id, MUTED);
        }
    }

    /// The agents of `root` on no team's work, and the tasks of none, beside
    /// the project's card `hub`.
    pub(super) fn no_teams_work(
        &mut self,
        hub: &str,
        root: &Path,
        map: Option<&str>,
        places: &BTreeMap<String, Slot>,
    ) {
        for agent in self.no_team(root) {
            let id = agent.card_id();
            // Ruvi refuses a map with a card that is there twice.
            if self.map.agents.contains_key(&id) {
                self.left_out += 1;
                continue;
            }
            self.lone(&id, agent, map, places.get(&id).copied());
            self.join(hub, &id, MUTED);
        }
        if self.has_plan_map(root) {
            let id = plan_id(root);
            self.plan_card(&id, map, places.get(&id).copied(), Some(&plan_map(root)));
            self.join(hub, &id, MUTED);
        }
    }

    /// The map of a team: its goals around it, and beyond each goal the
    /// other teams that work on it.
    pub(super) fn team(&mut self, area: &Area, goals: &[&Goal], areas: &[&Area]) {
        let goals = in_area(goals, &area.id);
        let loose = self.loose(area);
        if goals.is_empty() && loose.is_empty() {
            return;
        }
        let map = team_map(area);
        let on = Some(map.as_str());
        let mut wanted: Vec<_> = goals
            .iter()
            .map(|goal| {
                let here = goal.areas.iter().find(|used| used.id == area.id);
                let numbered = here.map(|used| slot(used.place));
                (goal_id(on, goal), numbered.into_iter().collect())
            })
            .collect();
        let other_id = |other: &Area| card_id("t", &Path::new(&map).join(&other.id));
        let mut shared: BTreeMap<String, (&Area, Vec<&Goal>)> = BTreeMap::new();
        for goal in &goals {
            for other in areas {
                if other.id != area.id && uses(goal, &other.id) {
                    let entry = shared.entry(other_id(other));
                    entry.or_insert((other, Vec::new())).1.push(goal);
                }
            }
        }
        // Those that stand on this map already keep their places.
        let there = shared.keys().filter(|id| self.places.has(id));
        let mut first = wanted.clone();
        first.extend(there.map(|id| (id.clone(), Vec::new())));
        let near = self.places.give(&first);
        for (id, (_, with)) in &shared {
            let first = near.get(&goal_id(on, with[0]));
            wanted.push((id.clone(), first.copied().map(beyond).into_iter().collect()));
        }
        wanted.extend(self.places_of(&loose));
        let places = self.places.give(&wanted);
        let at = |id: &str| places.get(id).copied();

        let card = team_card(area, &goals, &loose.counts(), On::Own);
        self.put(&map, on, Some(MIDDLE), None, card);
        self.put_loose(&map, &loose, &places);
        for goal in &goals {
            let id = goal_id(on, goal);
            self.goal(&id, goal, on, Some(&area.id), at(&id));
            self.join(&map, &id, link(is_busy(goal)));
        }
        for (id, (other, with)) in &shared {
            let all = in_area(&self.goals_of(&other.repo_root), &other.id);
            let opens = team_map(other);
            let mut card = team_card(other, &all, &self.loose(other).counts(), On::Narrow);
            // A long name goes on in this line.
            card.lines.insert(0, Vec::new());
            self.put(id, on, at(id), Some(&opens), card);
            for goal in with {
                let busy = working_in(goal, Some(&other.id)) > 0;
                self.join(&goal_id(on, goal), id, link(busy));
            }
        }
    }

    /// The map of a goal: its agents around it, and the teams they are of.
    pub(super) fn inside(&mut self, goal: &Goal, areas: &[&Area]) {
        let Some(map) = goal_map(goal) else {
            return;
        };
        let on = Some(map.as_str());
        let teams: Vec<&Area> = goal
            .areas
            .iter()
            .filter_map(|used| areas.iter().find(|area| area.id == used.id).copied())
            .collect();
        let team_id = |area: &Area| card_id("t", &Path::new(&map).join(&area.id));
        let task_id = |task: &Task| card_id("w", &Path::new(&map).join(&task.id));
        let goal_place = goal.areas.first().map_or(1, |used| used.place);
        let mut wanted: Vec<_> = teams
            .iter()
            .enumerate()
            .map(|(at, area)| (team_id(area), team_slots(goal_place, at, teams.len())))
            .collect();
        let across = teams.first().filter(|_| teams.len() == 1);
        let across = across.map(|_| team_slots(goal_place, 0, 1)[0]);
        for (index, task) in goal.tasks.iter().enumerate() {
            let side = teams.iter().position(|t| task.area.as_ref() == Some(&t.id));
            let side = side.filter(|_| teams.len() > 1);
            let number = task.place.unwrap_or(u32::try_from(index + 1).unwrap_or(1));
            let near = side.map_or_else(|| vec![numbered(number, across)], side_slots);
            wanted.push((task_id(task), near));
        }
        let gone = goal.draft.iter().flat_map(|draft| &draft.gone);
        // Another task may have its place now, and that one stays.
        let is_free = |gone: &&Gone| goal.tasks.iter().all(|task| task.place != gone.place);
        let gone: Vec<_> = gone.filter(is_free).filter(|_| goal.unread() > 0).collect();
        let gone_id = |gone: &Gone| card_id("x", &Path::new(&map).join(&gone.id));
        for gone in &gone {
            let near = gone.place.map(|place| numbered(place, across));
            wanted.push((gone_id(gone), near.into_iter().collect()));
        }
        let places = self.places.give(&wanted);
        let at = |id: &str| places.get(id).copied();
        for gone in gone {
            let id = gone_id(gone);
            self.put(&id, on, at(&id), None, gone_card(gone));
            self.join(&map, &id, MUTED);
        }

        let keys = self.scene.keys;
        self.put(
            &map,
            on,
            Some(MIDDLE),
            None,
            goal_card(goal, None, true, keys),
        );
        self.remember(&map, goal, None);
        for task in &goal.tasks {
            let (id, agent) = (task_id(task), self.agent_of(goal, task));
            let card = task_card(goal, task, agent, self.owed(task, goal), keys);
            self.put(&id, on, at(&id), None, card);
            self.remember(&id, goal, Some(task));
            let busy = task.needs_user() || task.state == TaskState::Working;
            self.join(&map, &id, link(busy));
        }
        for area in &teams {
            let id = team_id(area);
            let all = in_area(&self.goals_of(&area.repo_root), &area.id);
            let mut card = team_card(area, &all, &self.loose(area).counts(), On::Narrow);
            if teams.len() > 1 {
                // Its card is narrow: a long name goes on in this line.
                card.lines.insert(0, Vec::new());
            }
            self.put(&id, on, at(&id), Some(&team_map(area)), card);
            let theirs = |task: &&Task| task.area.as_ref() == Some(&area.id);
            let mut theirs = goal.tasks.iter().filter(theirs).peekable();
            if teams.len() == 1 || theirs.peek().is_none() {
                self.join(&map, &id, OK);
                continue;
            }
            for task in theirs {
                self.join(&task_id(task), &id, OK);
            }
        }
    }
}
