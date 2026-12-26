//! The key that tidies the project's map (decision `0056`): the only time
//! cards that have a place move, and they can be put back.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::team_map::Born;
use crate::team_places::{Slot, number_of};
use crate::team_together::Board;

/// The project's map as it was last drawn, to tidy it.
#[derive(Clone, Debug, Default)]
pub struct Tidy {
    pub root: PathBuf,
    pub board: Board,
    /// The id of each of the board's goals, in the same order.
    pub goals: Vec<String>,
}

impl Tidy {
    /// The new places of the cards that would move, and those they have now.
    /// `None` when the map is good enough as it is.
    pub fn moves(&self) -> Option<(Born, Born)> {
        let tidied = self.board.tidied();
        let teams = changed(&self.board.teams, &tidied.teams);
        let goals = self.goals.iter().zip(&self.board.goals).zip(&tidied.goals);
        let goals: Vec<_> = goals
            .filter(|((_, was), now)| was.1 != now.1)
            .map(|((id, was), now)| (id, was.1, now.1))
            .collect();
        if teams.is_empty() && goals.is_empty() {
            return None;
        }
        let born = |new: bool| -> Option<Born> {
            let pick = |was: Slot, now: Slot| number_of(if new { now } else { was });
            Some(Born {
                root: self.root.clone(),
                teams: teams
                    .iter()
                    .map(|&(id, was, now)| Some((id.clone(), pick(was, now)?)))
                    .collect::<Option<_>>()?,
                goals: goals
                    .iter()
                    .map(|&(id, was, now)| Some((id.clone(), pick(was, now)?)))
                    .collect::<Option<_>>()?,
            })
        };
        Some((born(true)?, born(false)?))
    }
}

fn changed<'a>(
    was: &'a BTreeMap<String, Slot>,
    now: &BTreeMap<String, Slot>,
) -> Vec<(&'a String, Slot, Slot)> {
    let moved = was.iter().filter_map(|(id, &from)| {
        let to = *now.get(id)?;
        (to != from).then_some((id, from, to))
    });
    moved.collect()
}

#[cfg(test)]
#[path = "team_tidy_tests.rs"]
mod tests;
