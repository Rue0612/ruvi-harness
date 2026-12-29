//! Where each card of the team map goes (harness decision `0034`): the
//! daemon gives a card a number, which never changes while the card exists,
//! and this turns the number into a column and a row.
//!
//! Cards without a number, such as an agent of no team, keep the place they
//! first got for as long as this Ruvi runs.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ruvi_harnessd::MAX_PLACE;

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

/// The numbers of the places straight above and below the near ones, which no
/// ring has. They are the last two the daemon takes.
const ABOVE: u32 = MAX_PLACE - 1;
const BELOW: u32 = MAX_PLACE;

/// The number that stands for `place`, for the daemon to keep.
pub fn number_of(place: Slot) -> Option<u32> {
    match place {
        (0, -1) => Some(1),
        (1, 0) => Some(2),
        (0, 1) => Some(3),
        (-1, 0) => Some(4),
        (1, -1) => Some(5),
        (1, 1) => Some(6),
        (-1, -1) => Some(7),
        (-1, 1) => Some(8),
        (0, -2) => Some(ABOVE),
        (0, 2) => Some(BELOW),
        (column, row) if (column == 1 || column == -1) && row.unsigned_abs() >= 2 => {
            let ring = u32::from(row.unsigned_abs());
            let offset = match (column, row.signum()) {
                (1, -1) => 0,
                (1, 1) => 1,
                (-1, -1) => 2,
                (-1, 1) => 3,
                _ => return None,
            };
            let number = 9 + (ring - 2) * 4 + offset;
            (number < ABOVE).then_some(number)
        }
        _ => None,
    }
}

/// The place of card number `number`, which starts at 1.
pub fn slot(number: u32) -> Slot {
    match number {
        ABOVE => return (0, -2),
        BELOW => return (0, 2),
        _ => {}
    }
    let index = usize::try_from(number.saturating_sub(1)).unwrap_or(usize::MAX);
    if let Some(near) = NEAR.get(index) {
        return *near;
    }
    let far = index - NEAR.len();
    let (column, side) = RING[far % RING.len()];
    let ring = i16::try_from(2 + far / RING.len()).unwrap_or(RINGS);
    (column, side * ring.min(RINGS))
}

/// The rows from the middle in which new teams are placed: enough for every
/// team of a project's map.
const TEAM_ROWS: i16 = 16;
/// The rows from the middle to which a tidy-up moves cards.
const TIDY_ROWS: i16 = 4;
/// How many places beyond the near ones a goal of several teams looks at.
const FURTHER: usize = 28;
/// What a place costs when its card is not in line with a team's, or another
/// card stands between them: more than a step or two.
const OUT_OF_SIGHT: i16 = 3;

/// Whether a team may be at `place`: not in a corner, which is for goals,
/// nor up the middle column, where no line can go from it.
pub fn is_team_place((column, row): Slot) -> bool {
    let corner = column != 0 && row.abs() == 1;
    !corner && (column != 0 || row.abs() == 1)
}

/// The places a tidy-up may move a card to: those near the middle that have
/// a number.
pub fn tidy_places() -> impl Iterator<Item = Slot> {
    (-TIDY_ROWS..=TIDY_ROWS)
        .flat_map(|row| [-1, 0, 1].map(|column| (column, row)))
        .filter(|&at| at != (0, 0) && number_of(at).is_some())
}

/// Every place next to or near the middle that a team may take, the nearest
/// first.
pub fn team_candidates() -> impl Iterator<Item = Slot> {
    let mut all: Vec<Slot> = (-TEAM_ROWS..=TEAM_ROWS)
        .flat_map(|row| [-1, 0, 1].map(|column| (column, row)))
        .filter(|&at| is_team_place(at))
        .collect();
    all.sort_by_key(|(column, row)| column.abs() + row.abs());
    all.into_iter()
}

/// The places for a team that shares goals with the teams at `mates`, which
/// has one for each shared goal, the best first.
pub fn near_teams(mates: &[Slot], taken: &BTreeSet<Slot>) -> Vec<Slot> {
    let cost = |&(column, row): &Slot| {
        let from_middle = 2 * (column.abs() + row.abs());
        let to_mates: i16 = mates
            .iter()
            .map(|mate| {
                let apart = (mate.0 - column).abs() + (mate.1 - row).abs();
                let diagonal = mate.0 != column && mate.1 != row;
                // A goal between two teams wants them on a diagonal, two apart.
                2 * (apart - 2).abs() + if diagonal { 0 } else { 2 }
            })
            .sum();
        (from_middle + to_mates, (column, row))
    };
    let mut free: Vec<Slot> = team_candidates().filter(|at| !taken.contains(at)).collect();
    free.sort_by_key(cost);
    free
}

/// The places for a goal of the teams at `teams`, the best first: near them,
/// and with none of `cards` between it and each of them.
pub fn between(teams: &[Slot], cards: &[Slot]) -> Vec<Slot> {
    let cost = |(column, row): Slot| -> i16 {
        let to = |team: &Slot| {
            let (across, down) = ((team.0 - column).abs(), (team.1 - row).abs());
            let inside = |a: i16, b: i16, x: i16| a.min(b) < x && x < a.max(b);
            let hides = |card: &Slot| {
                (across == 0 && card.0 == column && inside(row, team.1, card.1))
                    || (down == 0 && card.1 == row && inside(column, team.0, card.0))
            };
            let seen = (across == 0 || down == 0) && !cards.iter().any(hides);
            across + down + if seen { 0 } else { OUT_OF_SIGHT }
        };
        teams.iter().map(to).sum()
    };
    // Above and below the middle too: no line goes from there to it.
    let further = nearest().skip(NEAR.len()).take(FURTHER);
    let mut places: Vec<Slot> = NEAR
        .into_iter()
        .chain([(0, -2), (0, 2)])
        .chain(further)
        .collect();
    places.sort_by_key(|place| cost(*place));
    places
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

    /// Puts card `id` at `at`, where the daemon says it is.
    pub fn put(&mut self, id: String, at: Slot) {
        self.0.insert(id, at);
    }

    /// Where card `id` is.
    pub fn of(&self, id: &str) -> Option<Slot> {
        self.0.get(id).copied()
    }

    /// Forgets where card `id` is.
    pub fn forget(&mut self, id: &str) {
        self.0.remove(id);
    }

    /// Whether card `id` has a place.
    pub fn has(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }

    /// Forgets the cards that are not among `shown`.
    pub fn keep(&mut self, shown: &BTreeSet<&str>) {
        self.0.retain(|id, _| shown.contains(id.as_str()));
    }
}

#[cfg(test)]
#[path = "team_places_tests.rs"]
mod tests;
