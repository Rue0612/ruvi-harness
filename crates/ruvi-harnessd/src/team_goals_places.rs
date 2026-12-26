//! Cards that change places on a project's map (decision `0048`). The daemon
//! keeps a number for each card. Which number is the better place, the plugin
//! decides: only it knows where a number is on the screen.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use collective::team::areas::{Areas, MAX_PLACE};

use super::{Goals, Kept};
use crate::hidden_chars::show_hidden;

/// The new number of each card that moves, by its id.
type Moves = BTreeMap<String, u32>;

impl Kept {
    /// Checks the moves on the map of the project at `root`: its areas as
    /// they would be then, and the goals that change.
    fn moves(&self, root: &Path, teams: &Moves, goals: &Moves) -> Result<(Areas, Moves), String> {
        if teams
            .values()
            .chain(goals.values())
            .any(|&n| !(1..=MAX_PLACE).contains(&n))
        {
            return Err(format!("a card has a place from 1 to {MAX_PLACE}"));
        }
        let areas = self.areas.of(root).moved(teams);
        let areas = areas.map_err(|err| err.to_string())?;
        // A goal of one team is only on that team's map.
        let shown: BTreeMap<&String, u32> = self
            .goals
            .iter()
            .chain(
                self.drafts
                    .iter()
                    .map(|(id, draft)| (id, draft.goal()))
                    .collect::<Vec<_>>(),
            )
            .filter(|(_, goal)| goal.repo_root == root)
            .filter_map(|(id, goal)| Some((id, goal.place?)))
            .collect();
        if let Some(id) = goals.keys().find(|id| !shown.contains_key(id)) {
            let id = show_hidden(id);
            return Err(format!("the project's map has no goal `{id}`"));
        }
        let mut taken = BTreeSet::new();
        let teams_then = areas.list().iter().map(|area| area.place);
        let goals_then = shown.iter().map(|(id, was)| *goals.get(*id).unwrap_or(was));
        if let Some(n) = teams_then.chain(goals_then).find(|n| !taken.insert(*n)) {
            return Err(format!("two cards would have the place {n}"));
        }
        let changed = goals.iter().filter(|(id, n)| shown.get(id) != Some(n));
        Ok((areas, changed.map(|(id, n)| (id.clone(), *n)).collect()))
    }
}

impl Goals {
    /// Gives the cards in `teams` and `goals` new places on the map of the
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
                goal.place = Some(place);
                self.save(&id, goal);
            } else if let Some(draft) = kept.drafts.get_mut(&id) {
                draft.goal_mut().place = Some(place);
                self.save_draft(&id, draft);
            }
        }
        drop(kept);
        self.changes.tell();
        Ok(())
    }
}
