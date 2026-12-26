//! Where each card of the team map goes (harness decision `0034`): the
//! daemon gives a card a number, which never changes while the card exists,
//! and this turns the number into a column and a row.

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

#[cfg(test)]
#[path = "team_places_tests.rs"]
mod tests;
