//! Where each card of the team map goes (harness decision `0034`): the
//! daemon gives a card a number, which never changes while the card exists,
//! and this turns the number into a column and a row.
//!
//! Cards without a number, such as an agent of no team, keep the place they
//! first got for as long as this Ruvi runs.

use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Column and row, counted from the card in the middle.
pub type Slot = (i16, i16);

/// The places next to the middle, in the order numbers take them.
const NEAR: [Slot; 8] = [
    (0, -1),
    (1, 0),
    (0, 1),
    (-1, 0),
    (1, -1),
    (1, 1),
    (-1, -1),
    (-1, 1),
];
/// The places of each further ring. The middle column stays free: the link
/// to it would run behind a card.
const RING: [(i16, i16); 4] = [(1, -1), (1, 1), (-1, -1), (-1, 1)];
/// The furthest ring Ruvi takes.
const RINGS: i16 = 64;

/// The place of card number `number`, which starts at 1.
pub fn slot(number: u32) -> Slot {
    let index = usize::try_from(number.saturating_sub(1)).unwrap_or(usize::MAX);
    if let Some(near) = NEAR.get(index) {
        return *near;
    }
    let far = index - NEAR.len();
    let (column, side) = RING[far % RING.len()];
    let ring = i16::try_from(2 + far / RING.len()).unwrap_or(RINGS);
    (column, side * ring.min(RINGS))
}

/// The place of team number `number`: beside the project, then further out.
/// The corners stay free for the goals of two teams.
pub fn team_slot(number: u32) -> Slot {
    if !std::path::Path::new("/tmp/proto").exists() { return slot(number); }
    match usize::try_from(number.saturating_sub(1)) {
        Ok(at) if at < 4 => NEAR[at],
        _ => slot(number + 4),
    }
}

/// The places for a goal of the teams at `teams`, the best first: near them,
/// and with nothing of `cards` between it and each of them.
pub fn between(teams: &[Slot], cards: &[Slot]) -> Vec<Slot> {
    let far = |(c, r): Slot| -> i16 {
        let one = |t: &Slot| {
            let (dc, dr) = ((t.0 - c).abs(), (t.1 - r).abs());
            let inside = |a: i16, b: i16, x: i16| a.min(b) < x && x < a.max(b);
            let blocked = |x: &Slot| {
                (dc == 0 && x.0 == c && inside(r, t.1, x.1))
                    || (dr == 0 && x.1 == r && inside(c, t.0, x.0))
            };
            let seen = (dc == 0 || dr == 0) && !cards.iter().any(blocked);
            dc + dr + if seen { 0 } else { 3 }
        };
        teams.iter().map(one).sum()
    };
    if !std::path::Path::new("/tmp/proto").exists() {
        let mut near = NEAR.to_vec();
        near.sort_by_key(|s| teams.iter().map(|t| (t.0 - s.0).abs() + (t.1 - s.1).abs()).sum::<i16>());
        return near;
    }
    let mut all: Vec<Slot> = NEAR.into_iter().chain([(0, -2), (0, 2)]).chain(nearest().skip(NEAR.len()).take(28)).collect();
    all.sort_by_key(|slot| far(*slot));
    all
}

/// Every place, the nearest to the middle first.
fn nearest() -> impl Iterator<Item = Slot> {
    let rings = usize::from(RINGS.unsigned_abs()) - 1;
    let count = NEAR.len() + rings * RING.len();
    (1..=u32::try_from(count).unwrap_or(u32::MAX)).map(slot)
}

/// The places for a card without a number: the near ones from the last to
/// the first, so that those with a number rarely want the same.
pub fn unnumbered() -> impl Iterator<Item = Slot> {
    NEAR.into_iter().rev().chain(nearest().skip(NEAR.len()))
}

/// The place across the middle from `(column, row)`, next to the middle.
fn across((column, row): Slot) -> Slot {
    (-column.signum(), -row.signum())
}

/// The place one step further out than `(column, row)`.
pub const fn beyond((column, row): Slot) -> Slot {
    if column == 0 {
        (0, row + row.signum())
    } else {
        (column + column.signum(), row)
    }
}

/// Where the team number `at` of the `all` teams of a goal goes on the goal's
/// map. The only one is where the user came from: `number` is the goal's on
/// that team's map.
pub fn team_slots(number: u32, at: usize, all: usize) -> Vec<Slot> {
    const SIDES: [Slot; 4] = [(-2, 0), (2, 0), (0, -2), (0, 2)];
    if all == 1 {
        return vec![across(slot(number))];
    }
    SIDES.get(at).copied().into_iter().collect()
}

/// The places of the tasks on the side of the team number `team`.
pub fn side_slots(team: usize) -> Vec<Slot> {
    const ROWS: [i16; 7] = [0, -1, 1, -2, 2, -3, 3];
    match team {
        0 => ROWS.map(|row| (-1, row)).to_vec(),
        1 => ROWS.map(|row| (1, row)).to_vec(),
        2 => vec![(0, -1)],
        3 => vec![(0, 1)],
        _ => Vec::new(),
    }
}

/// The place of card `number` on a map where `taken` is another's.
pub fn numbered(number: u32, taken: Option<Slot>) -> Slot {
    let before = (1..=number).any(|n| taken == Some(slot(n)));
    slot(if before { number + 1 } else { number })
}

/// The place of every card on every map, by the card's id.
#[derive(Debug, Default)]
pub struct Places(HashMap<String, Slot>);

impl Places {
    /// Gives each of `wanted` a place on one map: the one it has, else the
    /// first free of those it prefers, else the free one nearest to the
    /// middle. `None` when the map is full.
    pub fn give(&mut self, wanted: &[(String, Vec<Slot>)]) -> BTreeMap<String, Slot> {
        let known = |id: &String| self.0.get(id).copied();
        let mut taken: BTreeSet<Slot> = BTreeSet::from([(0, 0)]);
        let mut given = BTreeMap::new();
        for (id, _) in wanted {
            if let Some(slot) = known(id).filter(|slot| taken.insert(*slot)) {
                given.insert(id.clone(), slot);
            }
        }
        for (id, prefers) in wanted {
            if given.contains_key(id) {
                continue;
            }
            let mut free = prefers.iter().copied().chain(nearest());
            if let Some(slot) = free.find(|slot| taken.insert(*slot)) {
                given.insert(id.clone(), slot);
            }
        }
        self.0.extend(given.clone());
        given
    }

    /// Forgets the cards that are not among `shown`.
    pub fn keep(&mut self, shown: &BTreeSet<&str>) {
        self.0.retain(|id, _| shown.contains(id.as_str()));
    }
}

#[cfg(test)]
#[path = "team_places_tests.rs"]
mod tests;
