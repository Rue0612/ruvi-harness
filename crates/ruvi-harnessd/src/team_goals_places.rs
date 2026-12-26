//! Cards that change places on a project's map (decision `0048`). The daemon
//! keeps a number for each card. Which number is the better place, the plugin
//! decides: only it knows where a number is on the screen.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use collective::team::areas::{Areas, MAX_PLACE};

use super::{Goal, Goals, Kept};
use crate::hidden_chars::show_hidden;

/// The new number of each card that moves, by its id.
type Moves = BTreeMap<String, u32>;

impl Kept {
    /// Checks the places on the map of the project at `root`: its areas as
    /// they would be then, and the goals that change.
    fn moves(&self, root: &Path, teams: &Moves, goals: &Moves) -> Result<(Areas, Moves), String> {
        let mut wanted = teams.values().chain(goals.values());
        if wanted.any(|n| !(1..=MAX_PLACE).contains(n)) {
            return Err(format!("a card has a place from 1 to {MAX_PLACE}"));
        }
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
        let then = |(id, goal): (&&String, &&Goal)| goals.get(*id).copied().or(goal.place);
        let theirs: Vec<u32> = shown.iter().filter_map(then).collect();
        let others = theirs.iter().copied().collect();
        let areas = self.areas.of(root).moved(teams, &others);
        let areas = areas.map_err(|err| err.to_string())?;
        let mut taken = BTreeSet::new();
        let mut all = areas.list().iter().map(|area| area.place).chain(theirs);
        if let Some(n) = all.find(|n| !taken.insert(*n)) {
            return Err(format!("two cards would have the place {n}"));
        }
        let changed = goals.iter().filter(|(id, n)| {
            let goal = shown.get(id);
            goal.is_some_and(|goal| !goal.chosen || goal.place != Some(**n))
        });
        Ok((areas, changed.map(|(id, n)| (id.clone(), *n)).collect()))
    }
}

impl Goals {
    /// Puts the cards in `teams` and `goals` at these places on the map of the
    /// project at `root`, all of them or none.
    ///
    /// # Errors
    ///
    /// Why they can't be there, or can't be written.
    pub fn set_places(&self, root: &Path, teams: &Moves, goals: &Moves) -> Result<(), String> {
        let mut kept = self.lock();
        let (areas, moved) = kept.moves(root, teams, goals)?;
        let teams_move = areas != kept.areas.of(root);
        if !teams_move && moved.is_empty() {
            return Ok(());
        }
        if teams_move {
            let set = kept.areas.set(root, areas);
            set.map_err(|err| err.to_string())?;
        }
        for (id, place) in moved {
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
