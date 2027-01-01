//! Where the teams and goals of a project's map are (decisions `0050` and
//! `0055`).

use std::collections::{BTreeMap, BTreeSet};

use std::path::Path;

use super::{Drawing, goal_id, team_id};
use crate::team_list::{Area, Goal, uses};
use crate::team_places::{Slot, slot};
use crate::team_tidy::Tidy;
use crate::team_together::Board;

/// The places of a project's map: of its teams by their ids, and of the goals
/// of teams by their ids.
pub(super) struct Placed<'a> {
    pub teams: BTreeMap<&'a str, Slot>,
    pub goals: BTreeMap<&'a str, Slot>,
}

impl Drawing<'_, '_> {
    /// Each card is where the daemon says, else where this Ruvi shows it. A
    /// new goal takes its place together with the teams it brings; a team
    /// that only has goals of its own goes near those it shares goals with;
    /// and a team that never had a goal has no place. `others` are the places
    /// of the cards without a number.
    pub(super) fn place_teams<'b>(
        &mut self,
        areas: &[&'b Area],
        goals: &[&Goal],
        here: &[&'b Goal],
        map: Option<&str>,
        others: BTreeSet<Slot>,
    ) -> Placed<'b> {
        let mut board = Board {
            others,
            ..Board::default()
        };
        let with_work = self.busy_teams(areas, goals);
        let busy = |area: &Area| with_work.contains(area.id.as_str());
        board
            .busy
            .extend(areas.iter().filter(|a| busy(a)).map(|a| a.id.clone()));
        for area in areas.iter().filter(|area| area.chosen) {
            board.teams.insert(area.id.clone(), slot(area.place));
        }
        // Those this Ruvi shows already keep their places.
        let mut held: Vec<&Area> = areas
            .iter()
            .copied()
            .filter(|a| !a.chosen && busy(a))
            .collect();
        held.sort_by_key(|area| area.place);
        for area in held {
            let free = |at: &Slot| !board.teams.values().any(|taken| taken == at);
            if let Some(at) = self.places.of(&team_id(area)).filter(free) {
                board.teams.insert(area.id.clone(), at);
            }
        }
        let known = |area: &str| areas.iter().any(|a| a.id == area);
        let teams_of = |goal: &Goal| -> Vec<String> {
            let ids = goal.areas.iter().map(|used| used.id.clone());
            ids.filter(|id| known(id)).collect()
        };
        let mut placed = BTreeMap::new();
        let mut new = Vec::new();
        for &goal in here {
            let chosen = goal.place.filter(|_| goal.chosen).map(slot);
            let at = chosen.or_else(|| self.places.of(&goal_id(map, goal)));
            match at {
                Some(at) => {
                    board.goals.push((teams_of(goal), at));
                    placed.insert(goal.id.as_str(), at);
                }
                None => new.push(goal),
            }
        }
        // In the daemon's order, so that after Ruvi starts again the goals
        // take their places in the same turn.
        new.sort_by_key(|goal| goal.place);
        for goal in new {
            let teams = teams_of(goal);
            if teams.is_empty() {
                continue;
            }
            if let Some(at) = board.add_goal(&teams) {
                placed.insert(goal.id.as_str(), at);
            }
        }
        let mut alone: Vec<&Area> = areas.to_vec();
        alone.retain(|area| busy(area) && !board.teams.contains_key(&area.id));
        alone.sort_by_key(|area| area.place);
        for area in alone {
            let theirs = goals.iter().filter(|goal| uses(goal, &area.id));
            let mates: Vec<Slot> = theirs
                .flat_map(|goal| &goal.areas)
                .filter_map(|used| board.teams.get(&used.id).copied())
                .collect();
            board.add_team(&area.id, &mates);
        }
        let mut teams = BTreeMap::new();
        for &area in areas {
            let id = team_id(area);
            if let Some(&at) = board.teams.get(&area.id) {
                self.places.put(id, at);
                teams.insert(area.id.as_str(), at);
            } else {
                self.places.forget(&id);
            }
        }
        Placed {
            teams,
            goals: placed,
        }
    }
}

/// The project's map as drawn at `places`, by the cards' ids.
pub(super) fn snapshot(
    root: &Path,
    areas: &[&Area],
    here: &[&Goal],
    busy: &BTreeSet<&str>,
    places: &BTreeMap<String, Slot>,
) -> Tidy {
    let mut tidy = Tidy {
        root: root.to_path_buf(),
        ..Tidy::default()
    };
    let mut others: BTreeMap<&String, Slot> = places.iter().map(|(id, at)| (id, *at)).collect();
    for area in areas {
        let Some(at) = others.remove(&team_id(area)) else {
            continue;
        };
        tidy.board.teams.insert(area.id.clone(), at);
        if busy.contains(area.id.as_str()) {
            tidy.board.busy.insert(area.id.clone());
        }
    }
    for goal in here {
        let Some(at) = others.remove(&goal_id(None, goal)) else {
            continue;
        };
        let teams = goal.areas.iter().map(|used| used.id.clone()).collect();
        tidy.board.goals.push((teams, at));
        tidy.goals.push(goal.id.clone());
    }
    tidy.board.others = others.into_values().collect();
    tidy
}
