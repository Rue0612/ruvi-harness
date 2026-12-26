//! Picks the places of a goal and of the teams it brings to the project's map
//! together, by how the whole map reads then (decision `0055`). No card that
//! has a place moves.

use std::collections::{BTreeMap, BTreeSet};

use crate::team_lines::{Link, seconds};
use crate::team_places::{Slot, between, is_team_place, near_teams, team_candidates, tidy_places};

/// The middle of a map.
const MIDDLE: Slot = (0, 0);
/// The most teams of one goal tried together; more than these take their
/// places first, one at a time.
const TOGETHER: usize = 3;
/// The free places tried for each new team.
const TEAM_TRIES: usize = 8;
/// The free places tried for the goal, and with three new teams.
const GOAL_TRIES: usize = 8;
const GOAL_TRIES_OF_MANY: usize = 4;
/// The places tried for a team that comes without a goal of the map.
const ALONE_TRIES: usize = 10;
/// The rows from the middle that a new card stays within: it goes further only
/// when there is no place within them.
const NEAR_ROWS: u16 = 4;
/// Seconds that each place further from the middle is worth, so that a map
/// stays close.
const FAR: f64 = 0.5;
/// The most cards that a tidy-up moves or swaps, one at a time.
const TIDY_MOVES: usize = 2;
/// The seconds a move must save, so that nothing moves for little.
const WORTH: f64 = 1.0;

/// The cards of a project's map while places are picked.
#[derive(Clone, Debug, Default)]
pub struct Board {
    /// Each team that has a place, by its id.
    pub teams: BTreeMap<String, Slot>,
    /// The teams that have a card now: the others only keep their place.
    pub busy: BTreeSet<String>,
    /// The teams and the place of each goal that has one.
    pub goals: Vec<(Vec<String>, Slot)>,
    /// The places of the cards that are neither.
    pub others: BTreeSet<Slot>,
}

impl Board {
    /// The places no new card may take.
    fn taken(&self) -> BTreeSet<Slot> {
        let goals = self.goals.iter().map(|goal| goal.1);
        let cards = self.teams.values().copied().chain(goals);
        cards
            .chain(self.others.iter().copied())
            .chain([MIDDLE])
            .collect()
    }

    /// The seconds to read the lines of the map as it is.
    pub fn seconds(&self) -> f64 {
        let busy = self.teams.iter().filter(|(id, _)| self.busy.contains(*id));
        let cards: BTreeSet<Slot> = busy
            .map(|(_, at)| *at)
            .chain(self.goals.iter().map(|goal| goal.1))
            .chain(self.others.iter().copied())
            .chain([MIDDLE])
            .collect();
        let mut links = Vec::new();
        for (number, (teams, from)) in (1..).zip(&self.goals) {
            let to = teams.iter().filter_map(|id| self.teams.get(id));
            links.extend(to.map(|&to| Link {
                goal: number,
                from: *from,
                to,
            }));
        }
        seconds(&cards, &links)
    }

    /// The map after the moves that make it read best: a card goes to a free
    /// place, or swaps with another. Cards that are not teams with a card or
    /// goals stay, and so does the place of an idle team.
    #[must_use]
    pub fn tidied(&self) -> Self {
        let mut best = (self.seconds(), self.clone());
        // No further out than the map reaches now: it would leave the screen.
        let rows = self
            .teams
            .values()
            .chain(self.goals.iter().map(|goal| &goal.1));
        let reach = rows.chain(&self.others).map(|at| at.1.unsigned_abs()).max();
        let reach = reach.unwrap_or_default();
        for _ in 0..TIDY_MOVES {
            let current = best.1.clone();
            let mut next = None;
            let mut cost = best.0 - WORTH;
            for from in current.movable() {
                for to in tidy_places().filter(|to| to.1.unsigned_abs() <= reach) {
                    let Some(moved) = current.swapped(from, to) else {
                        continue;
                    };
                    let seconds = moved.seconds();
                    if seconds < cost {
                        (cost, next) = (seconds, Some(moved));
                    }
                }
            }
            let Some(next) = next else {
                break;
            };
            best = (cost, next);
        }
        best.1
    }

    /// The places of the cards that may move.
    fn movable(&self) -> Vec<Slot> {
        let teams = self.teams.iter().filter(|(id, _)| self.busy.contains(*id));
        let teams = teams.map(|(_, at)| *at);
        teams.chain(self.goals.iter().map(|goal| goal.1)).collect()
    }

    /// The map with the card at `from` at `to`, and the one that was there at
    /// `from`. `None` when that can't be.
    fn swapped(&self, from: Slot, to: Slot) -> Option<Self> {
        let idle = self.teams.iter().filter(|(id, _)| !self.busy.contains(*id));
        let kept = idle.map(|(_, at)| *at).chain(self.others.iter().copied());
        if from == to || kept.chain([MIDDLE]).any(|at| at == to) {
            return None;
        }
        let mut board = self.clone();
        let swap = |at: &mut Slot| {
            if *at == from {
                *at = to;
            } else if *at == to {
                *at = from;
            }
        };
        for (id, at) in &mut board.teams {
            if self.busy.contains(id) {
                swap(at);
                if !is_team_place(*at) {
                    return None;
                }
            }
        }
        board.goals.iter_mut().for_each(|goal| swap(&mut goal.1));
        Some(board)
    }

    /// Places a goal of `teams`, and those of them that have no place, and
    /// says where the goal is. `None` when the map is full.
    pub fn add_goal(&mut self, teams: &[String]) -> Option<Slot> {
        self.busy.extend(teams.iter().cloned());
        let mut new: Vec<&String> = teams
            .iter()
            .filter(|id| !self.teams.contains_key(*id))
            .collect();
        while new.len() > TOGETHER {
            self.add_team(new.remove(0), &[]);
        }
        let taken = self.taken();
        let free = team_candidates().filter(|at| !taken.contains(at));
        let mut free = nearest_rows(free, new.len());
        free.truncate(TEAM_TRIES);
        let mut sets = vec![Vec::new()];
        for _ in &new {
            sets = sets
                .iter()
                .flat_map(|set: &Vec<Slot>| {
                    let others = free.iter().filter(|at| !set.contains(at));
                    others.map(|&at| set.iter().copied().chain([at]).collect())
                })
                .collect();
        }
        let tries = if new.len() < TOGETHER {
            GOAL_TRIES
        } else {
            GOAL_TRIES_OF_MANY
        };
        let mut best: Option<(f64, Board, Slot)> = None;
        for set in sets {
            let mut board = self.clone();
            board
                .teams
                .extend(new.iter().map(|id| (*id).clone()).zip(set.iter().copied()));
            let theirs: Vec<Slot> = teams
                .iter()
                .filter_map(|id| board.teams.get(id).copied())
                .collect();
            let cards: Vec<Slot> = board.teams.values().copied().chain([MIDDLE]).collect();
            let taken = board.taken();
            let free = between(&theirs, &cards).into_iter();
            let free = nearest_rows(free.filter(|at| !taken.contains(at)), 1);
            for at in free.into_iter().take(tries) {
                board.goals.push((teams.to_vec(), at));
                let cost = board.seconds() + far(&set);
                if best.as_ref().is_none_or(|best| cost < best.0) {
                    best = Some((cost, board.clone(), at));
                }
                board.goals.pop();
            }
        }
        let (_, board, at) = best?;
        *self = board;
        Some(at)
    }

    /// Places team `id`, which shares goals with the teams at `mates`, one
    /// for each shared goal.
    pub fn add_team(&mut self, id: &str, mates: &[Slot]) -> Option<Slot> {
        self.busy.insert(id.to_owned());
        let near = nearest_rows(near_teams(mates, &self.taken()).into_iter(), 1);
        let cost = |at: &Slot| {
            let mut board = self.clone();
            board.teams.insert(id.to_owned(), *at);
            board.seconds() + far(&[*at])
        };
        let tried = near.into_iter().take(ALONE_TRIES);
        let at = tried
            .map(|at| (cost(&at), at))
            .min_by(|a, b| a.0.total_cmp(&b.0))?
            .1;
        self.teams.insert(id.to_owned(), at);
        Some(at)
    }
}

/// The `places` within [`NEAR_ROWS`], in their order, and with fewer than
/// `need` of them, the first ones further out too.
fn nearest_rows(places: impl Iterator<Item = Slot>, need: usize) -> Vec<Slot> {
    let (mut near, far): (Vec<Slot>, Vec<Slot>) =
        places.partition(|at| at.1.unsigned_abs() <= NEAR_ROWS);
    let missing = need.saturating_sub(near.len());
    near.extend(far.into_iter().take(missing));
    near
}

fn far(new: &[Slot]) -> f64 {
    let steps = new
        .iter()
        .map(|at| at.0.unsigned_abs() + at.1.unsigned_abs());
    steps.map(|steps| FAR * f64::from(steps)).sum()
}

#[cfg(test)]
#[path = "team_together_tests.rs"]
mod tests;
