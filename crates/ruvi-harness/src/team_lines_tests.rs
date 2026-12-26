use std::collections::BTreeSet;

use super::*;

fn line(cards: &[Slot], from: Slot, to: Slot) -> f64 {
    let cards: BTreeSet<Slot> = cards.iter().copied().chain([from, to]).collect();
    seconds(&cards, &[Link { goal: 1, from, to }])
}

#[test]
fn a_line_to_the_next_card_is_read_at_once() {
    assert!(line(&[], (1, 0), (1, 1)) < 0.5);
}

#[test]
fn a_card_on_the_way_costs_the_corners_round_it() {
    let clear = line(&[], (1, 0), (1, 2));
    let round = line(&[(1, 1)], (1, 0), (1, 2));
    assert!(round > clear + 2.0 * CORNER - 0.1, "{clear} {round}");
    assert!(round < HIDDEN, "{round}");
}

/// A card has four sides, and each takes two lines: a ninth can't leave it.
#[test]
fn a_line_with_no_way_left_is_hidden() {
    let from = (0, 0);
    let targets: Vec<Slot> = [-3, -2, 2, 3]
        .iter()
        .flat_map(|&row| [-1, 0, 1].map(|column| (column, row)))
        .take(9)
        .collect();
    let cards: BTreeSet<Slot> = targets.iter().copied().chain([from]).collect();
    let links: Vec<Link> = (1..)
        .zip(&targets)
        .map(|(goal, &to)| Link { goal, from, to })
        .collect();
    assert!(seconds(&cards, &links) >= HIDDEN);
    assert!(seconds(&cards, &links[..1]) < HIDDEN);
}

#[test]
fn far_cards_are_on_the_grid_too() {
    assert!(line(&[], (1, 30), (1, 31)) < 0.5);
}
