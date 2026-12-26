//! The places of teams and goals on a project's map (decision `0050`). The
//! daemon keeps a number for each. Which number is a good place, the plugin
//! decides: only it knows where a number is on the screen. A number that was
//! never picked stands for no place.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use collective::team::areas::{Areas, MAX_PLACE};

use super::{Goal, Goals, Kept};
use crate::hidden_chars::show_hidden;

/// The number of each card, by its id.
type Numbers = BTreeMap<String, u32>;

impl Kept {
    /// Checks the places on the map of the project at `root`: its areas as
    /// they would be then, and the goals that change.
    fn changes(
        &self,
        root: &Path,
        teams: &Numbers,
        goals: &Numbers,
    ) -> Result<(Areas, Numbers), String> {
        let mut wanted = teams.values().chain(goals.values());
        if wanted.any(|n| !(1..=MAX_PLACE).contains(n)) {
            return Err(format!("a card has a place from 1 to {MAX_PLACE}"));
        }
        let areas = self.areas.of(root).moved(teams);
        let areas = areas.map_err(|err| err.to_string())?;
        // A goal of one team is only on that team's map.
        let drafts = self.drafts.iter().map(|(id, draft)| (id, draft.goal()));
        let shown: BTreeMap<&String, &Goal> = self
            .goals
            .iter()
            .chain(drafts.collect::<Vec<_>>())
            .filter(|(_, goal)| goal.repo_root == root && goal.place.is_some())
            .collect();
        if let Some(id) = goals.keys().find(|id| !shown.contains_key(id)) {
            let id = show_hidden(id);
            return Err(format!("the project's map has no goal `{id}`"));
        }
        unshared(&areas, &shown, goals)?;
        let changes = goals.iter().filter(|(id, n)| {
            let goal = shown.get(id);
            goal.is_some_and(|goal| !goal.chosen || goal.place != Some(**n))
        });
        Ok((areas, changes.map(|(id, n)| (id.clone(), *n)).collect()))
    }
}

/// No two goals have one number, and a picked team shares its number with no
/// other team and no picked goal. A team never put anywhere only has a number.
fn unshared(
    areas: &Areas,
    shown: &BTreeMap<&String, &Goal>,
    wanted: &Numbers,
) -> Result<(), String> {
    let twice = |n: u32| format!("two cards would have the place {n}");
    let mut teams = BTreeSet::new();
    for area in areas.list().iter().filter(|area| area.chosen) {
        if !teams.insert(area.place) {
            return Err(twice(area.place));
        }
    }
    let mut goals = BTreeSet::new();
    for (id, goal) in shown {
        let new = wanted.get(*id).copied();
        let Some(n) = new.or(goal.place) else {
            continue;
        };
        let picked = new.is_some() || goal.chosen;
        if !goals.insert(n) || (picked && teams.contains(&n)) {
            return Err(twice(n));
        }
    }
    Ok(())
}

impl Goals {
    /// Keeps the places of teams and goals on the map of the project at
    /// `root`, all of them or none.
    ///
    /// # Errors
    ///
    /// Why they can't be there, or can't be written.
    pub fn set_places(&self, root: &Path, teams: &Numbers, goals: &Numbers) -> Result<(), String> {
        let mut kept = self.lock();
        let (areas, changes) = kept.changes(root, teams, goals)?;
        let teams_change = areas != kept.areas.of(root);
        if !teams_change && changes.is_empty() {
            return Ok(());
        }
        if teams_change {
            let set = kept.areas.set(root, areas);
            set.map_err(|err| err.to_string())?;
        }
        for (id, place) in changes {
            if let Some(goal) = kept.goals.get_mut(&id) {
                (goal.place, goal.chosen) = (Some(place), true);
                self.save(&id, goal);
            } else if let Some(draft) = kept.drafts.get_mut(&id) {
                let goal = draft.goal_mut();
                (goal.place, goal.chosen) = (Some(place), true);
                self.save_draft(&id, draft);
            }
        }
        drop(kept);
        self.changes.tell();
        Ok(())
    }
}
