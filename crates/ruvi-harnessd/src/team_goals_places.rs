//! The places of goals on a project's map (decision `0050`). The daemon keeps
//! a number for each. Which number is a good place, the plugin decides: only
//! it knows where a number is on the screen. Teams have numbers of their own,
//! which stand for other places.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use collective::team::areas::MAX_PLACE;

use super::{Goal, Goals, Kept};
use crate::hidden_chars::show_hidden;

/// The number of each goal, by its id.
type Numbers = BTreeMap<String, u32>;

impl Kept {
    /// Checks `wanted` for the map of the project at `root`, and returns those
    /// that change something.
    fn changes(&self, root: &Path, wanted: &Numbers) -> Result<Numbers, String> {
        if wanted.values().any(|n| !(1..=MAX_PLACE).contains(n)) {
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
        if let Some(id) = wanted.keys().find(|id| !shown.contains_key(id)) {
            let id = show_hidden(id);
            return Err(format!("the project's map has no goal `{id}`"));
        }
        let then = shown
            .iter()
            .filter_map(|(id, goal)| wanted.get(*id).copied().or(goal.place));
        let mut taken = BTreeSet::new();
        for n in then {
            if !taken.insert(n) {
                return Err(format!("two goals would have the place {n}"));
            }
        }
        let changes = wanted.iter().filter(|(id, n)| {
            let goal = shown.get(id);
            goal.is_some_and(|goal| !goal.chosen || goal.place != Some(**n))
        });
        Ok(changes.map(|(id, n)| (id.clone(), *n)).collect())
    }
}

impl Goals {
    /// Keeps the places of goals on the map of the project at `root`, all of
    /// them or none.
    ///
    /// # Errors
    ///
    /// Why they can't be there.
    pub fn set_places(&self, root: &Path, wanted: &Numbers) -> Result<(), String> {
        let mut kept = self.lock();
        let changes = kept.changes(root, wanted)?;
        if changes.is_empty() {
            return Ok(());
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
