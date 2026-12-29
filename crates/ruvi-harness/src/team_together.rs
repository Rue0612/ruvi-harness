//! Picks the places of a goal and of the teams it brings to the project's map
//! together, by how the whole map reads then (decision `0055`). No card that
//! has a place moves.

use std::collections::{BTreeMap, BTreeSet};

use crate::team_lines::{Link, Scorer};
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
    #[cfg(test)]
    pub fn seconds(&self) -> f64 {
        let mut scorer = Scorer::default();
        let mut scratch = ScoreScratch::default();
        self.seconds_within(&mut scorer, &mut scratch, f64::INFINITY)
    }

    fn seconds_within(&self, scorer: &mut Scorer, scratch: &mut ScoreScratch, cutoff: f64) -> f64 {
        scratch.cards.clear();
        scratch.cards.extend(
            self.teams
                .iter()
                .filter(|(id, _)| self.busy.contains(*id))
                .map(|(_, &at)| at),
        );
        scratch.cards.extend(self.goals.iter().map(|goal| goal.1));
        scratch.cards.extend(self.others.iter().copied());
        scratch.cards.push(MIDDLE);

        scratch.links.clear();
        for (number, (teams, from)) in (1..).zip(&self.goals) {
            for id in teams {
                if let Some(&to) = self.teams.get(id) {
                    scratch.links.push(Link {
                        goal: number,
                        from: *from,
                        to,
                    });
                }
            }
        }
        scorer.seconds_within(&scratch.cards, &scratch.links, cutoff)
    }

    /// The map after the moves that make it read best: a card goes to a free
    /// place, or swaps with another. Cards that are not teams with a card or
    /// goals stay, and so does the place of an idle team.
    #[must_use]
    pub fn tidied(&self) -> Self {
        let mut scorer = Scorer::default();
        let mut scratch = ScoreScratch::default();
        let mut best_cost = self.seconds_within(&mut scorer, &mut scratch, f64::INFINITY);
        let mut best = self.clone();
        // No further out than the map reaches now: it would leave the screen.
        let rows = self
            .teams
            .values()
            .chain(self.goals.iter().map(|goal| &goal.1));
        let reach = rows.chain(&self.others).map(|at| at.1.unsigned_abs()).max();
        let reach = reach.unwrap_or_default();
        let places: Vec<Slot> = tidy_places()
            .filter(|to| to.1.unsigned_abs() <= reach)
            .collect();
        for _ in 0..TIDY_MOVES {
            let mut best_swap = None;
            let mut cost = best_cost - WORTH;
            for from in best.movable() {
                for &to in &places {
                    if !best.can_swap(from, to) {
                        continue;
                    }
                    best.apply_swap(from, to);
                    let seconds = best.seconds_within(&mut scorer, &mut scratch, cost);
                    best.apply_swap(from, to);
                    if seconds < cost {
                        (cost, best_swap) = (seconds, Some((from, to)));
                    }
                }
            }
            let Some((from, to)) = best_swap else {
                break;
            };
            best.apply_swap(from, to);
            best_cost = cost;
        }
        best
    }

    /// The places of the cards that may move.
    fn movable(&self) -> Vec<Slot> {
        let teams = self.teams.iter().filter(|(id, _)| self.busy.contains(*id));
        let teams = teams.map(|(_, at)| *at);
        teams.chain(self.goals.iter().map(|goal| goal.1)).collect()
    }

    /// Whether the card at `from` can swap with `to`.
    fn can_swap(&self, from: Slot, to: Slot) -> bool {
        let idle = self.teams.iter().filter(|(id, _)| !self.busy.contains(*id));
        let kept = idle.map(|(_, at)| *at).chain(self.others.iter().copied());
        if from == to || kept.chain([MIDDLE]).any(|at| at == to) {
            return false;
        }
        for (id, &at) in &self.teams {
            if self.busy.contains(id) {
                let next = if at == from {
                    to
                } else if at == to {
                    from
                } else {
                    continue;
                };
                if !is_team_place(next) {
                    return false;
                }
            }
        }
        true
    }

    /// Swaps the cards at `from` and `to` in place. Applying twice restores the
    /// board.
    fn apply_swap(&mut self, from: Slot, to: Slot) {
        let swap = |at: &mut Slot| {
            if *at == from {
                *at = to;
            } else if *at == to {
                *at = from;
            }
        };
        for (id, at) in &mut self.teams {
            if self.busy.contains(id) {
                swap(at);
            }
        }
        self.goals.iter_mut().for_each(|goal| swap(&mut goal.1));
    }

    /// Places a goal of `teams`, and those of them that have no place, and
    /// says where the goal is. `None` when the map is full.
    pub fn add_goal(&mut self, teams: &[String]) -> Option<Slot> {
        self.busy.extend(teams.iter().cloned());
        let mut new: Vec<String> = teams
            .iter()
            .filter(|id| !self.teams.contains_key(*id))
            .cloned()
            .collect();
        while new.len() > TOGETHER {
            let first = new.remove(0);
            self.add_team(&first, &[]);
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
        let mut scorer = Scorer::default();
        let mut scratch = ScoreScratch::default();
        let base_cards: Vec<Slot> = self.teams.values().copied().chain([MIDDLE]).collect();
        let mut cards = Vec::with_capacity(base_cards.len() + new.len());
        let mut best: Option<(f64, Vec<Slot>, Slot)> = None;
        for set in sets {
            let far_cost = far(&set);
            if best.as_ref().is_some_and(|best| far_cost >= best.0) {
                continue;
            }
            for (id, &at) in new.iter().zip(&set) {
                self.teams.insert(id.clone(), at);
            }
            let theirs: Vec<Slot> = teams
                .iter()
                .filter_map(|id| self.teams.get(id).copied())
                .collect();
            cards.clear();
            cards.extend_from_slice(&base_cards);
            cards.extend_from_slice(&set);
            let free = between(&theirs, &cards).into_iter();
            let free = nearest_rows(
                free.filter(|at| !taken.contains(at) && !set.contains(at)),
                1,
            );
            self.goals.push((teams.to_vec(), MIDDLE));
            for at in free.into_iter().take(tries) {
                if let Some(goal) = self.goals.last_mut() {
                    goal.1 = at;
                }
                let cutoff = match &best {
                    Some((best_cost, _, _)) => {
                        let budget = best_cost - far_cost;
                        if budget <= 0.0 {
                            break;
                        }
                        budget.next_up()
                    }
                    None => f64::INFINITY,
                };
                let seconds = self.seconds_within(&mut scorer, &mut scratch, cutoff);
                let cost = seconds + far_cost;
                if best.as_ref().is_none_or(|best| cost < best.0) {
                    best = Some((cost, set.clone(), at));
                }
            }
            self.goals.pop();
            for id in &new {
                self.teams.remove(id);
            }
        }
        let (_, best_set, at) = best?;
        self.teams.extend(new.into_iter().zip(best_set));
        self.goals.push((teams.to_vec(), at));
        Some(at)
    }

    /// Places team `id`, which shares goals with the teams at `mates`, one
    /// for each shared goal.
    pub fn add_team(&mut self, id: &str, mates: &[Slot]) -> Option<Slot> {
        self.busy.insert(id.to_owned());
        let near = nearest_rows(near_teams(mates, &self.taken()).into_iter(), 1);
        let mut scorer = Scorer::default();
        let mut scratch = ScoreScratch::default();
        let mut best: Option<(f64, Slot)> = None;
        for at in near.into_iter().take(ALONE_TRIES) {
            let far_cost = far(&[at]);
            let cutoff = match best {
                Some((best_cost, _)) => {
                    let budget = best_cost - far_cost;
                    if budget <= 0.0 {
                        continue;
                    }
                    budget.next_up()
                }
                None => f64::INFINITY,
            };
            self.teams.insert(id.to_owned(), at);
            let seconds = self.seconds_within(&mut scorer, &mut scratch, cutoff);
            self.teams.remove(id);
            let cost = seconds + far_cost;
            if best.is_none_or(|(best_cost, _)| cost.total_cmp(&best_cost).is_lt()) {
                best = Some((cost, at));
            }
        }
        let (_, at) = best?;
        self.teams.insert(id.to_owned(), at);
        Some(at)
    }
}

#[derive(Default)]
struct ScoreScratch {
    cards: Vec<Slot>,
    links: Vec<Link>,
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
