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

#[test]
fn scorer_reuses_workspace_buffers_without_reallocating() {
    let cards = [(0, 0), (0, -1), (1, 0), (-1, 0), (1, -2), (-1, 2)];
    let links = [
        Link {
            goal: 1,
            from: (0, -1),
            to: (1, -2),
        },
        Link {
            goal: 1,
            from: (0, -1),
            to: (-1, 2),
        },
        Link {
            goal: 2,
            from: (1, 0),
            to: (-1, 0),
        },
    ];
    let mut scorer = Scorer::default();
    let first = scorer.seconds(&cards, &links);
    let ptrs = (
        scorer.card.as_ptr(),
        scorer.used.as_ptr(),
        scorer.who.as_ptr(),
        scorer.cost.as_ptr(),
        scorer.stamp.as_ptr(),
        scorer.came.as_ptr(),
        scorer.order.as_ptr(),
    );
    let caps = (
        scorer.card.capacity(),
        scorer.cost.capacity(),
        scorer.came.capacity(),
        scorer.order.capacity(),
    );
    for _ in 0..10 {
        let again = scorer.seconds(&cards, &links);
        assert!((again - first).abs() < 1e-12, "{again} vs {first}");
        assert_eq!(
            (
                scorer.card.as_ptr(),
                scorer.used.as_ptr(),
                scorer.who.as_ptr(),
                scorer.cost.as_ptr(),
                scorer.stamp.as_ptr(),
                scorer.came.as_ptr(),
                scorer.order.as_ptr(),
            ),
            ptrs,
            "Scorer reallocated buffers on repeated evaluations"
        );
        assert_eq!(
            (
                scorer.card.capacity(),
                scorer.cost.capacity(),
                scorer.came.capacity(),
                scorer.order.capacity(),
            ),
            caps
        );
    }
}

#[test]
fn seconds_within_stops_early_when_cutoff_is_exceeded_and_is_exact_below() {
    let cards = [
        (0, 0),
        (0, -1),
        (1, 0),
        (0, 1),
        (-1, 0),
        (1, -2),
        (-1, 2),
        (1, 2),
    ];
    let links = [
        Link {
            goal: 1,
            from: (0, -1),
            to: (-1, 2),
        },
        Link {
            goal: 1,
            from: (0, -1),
            to: (1, 2),
        },
        Link {
            goal: 2,
            from: (1, -2),
            to: (-1, 0),
        },
        Link {
            goal: 2,
            from: (1, -2),
            to: (0, 1),
        },
    ];
    let mut scorer = Scorer::default();
    let full = scorer.seconds(&cards, &links);
    let gen_before = scorer.generation;

    // A generous cutoff returns the exact same score.
    let exact = scorer.seconds_within(&cards, &links, full + 1.0);
    assert!((exact - full).abs() < 1e-12, "{exact} vs {full}");
    assert_eq!(scorer.generation - gen_before, 4);

    // A very tight cutoff exits before drawing any links via the suffix bound.
    let gen_tight = scorer.generation;
    let pruned_zero = scorer.seconds_within(&cards, &links, 0.5);
    assert!(pruned_zero >= 0.5, "{pruned_zero}");
    assert_eq!(scorer.generation, gen_tight, "expected zero links drawn");

    // A mid-way cutoff exits before drawing all links.
    let gen_mid = scorer.generation;
    let cutoff = full * 0.5;
    let pruned_mid = scorer.seconds_within(&cards, &links, cutoff);
    assert!(pruned_mid >= cutoff, "{pruned_mid} < {cutoff}");
    assert!(
        (scorer.generation - gen_mid) < 4,
        "expected early stop before drawing all 4 links"
    );
}
