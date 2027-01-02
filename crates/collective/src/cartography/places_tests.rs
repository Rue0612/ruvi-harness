use super::*;

/// Three groups of six parts. In each, the first uses the others.
fn groups() -> (Vec<String>, BTreeSet<(usize, usize)>) {
    let names = (0..18).map(|n| format!("part{n:02}")).collect();
    let uses = (0..18).filter(|n| n % 6 != 0).map(|n| (n / 6 * 6, n));
    (names, uses.collect())
}

fn strs(names: &[String]) -> Vec<&str> {
    names.iter().map(String::as_str).collect()
}

fn moved(before: &Places, after: &Places) -> usize {
    let differs = |(name, at): &(&String, &(usize, usize))| after.get(*name) != Some(*at);
    before.iter().filter(differs).count()
}

#[test]
fn every_part_has_a_cell_of_its_own() {
    for count in [0, 1, 2, 3, 5, 17, 130, 200] {
        let names: Vec<_> = (0..count).map(|n| format!("p{n}")).collect();
        let uses = (1..count).map(|n| (n - 1, n)).collect();
        let places = arrange(&strs(&names), &uses, &Places::new());
        let cells: BTreeSet<_> = places.values().collect();
        assert_eq!((places.len(), cells.len()), (count, count));
    }
}

#[test]
fn linked_parts_fit_one_screen_with_the_user_over_the_used() {
    let (names, uses) = groups();
    let places = arrange(&strs(&names), &uses, &Places::new());
    for group in names.chunks(6) {
        let at: Vec<_> = group.iter().map(|name| places[name]).collect();
        let wide = |of: fn(&(usize, usize)) -> usize| {
            let of_all = || at.iter().map(of);
            of_all().max().unwrap() - of_all().min().unwrap() + 1
        };
        assert!(wide(|at| at.0) <= VIEW.0 && wide(|at| at.1) <= VIEW.1);
        assert!(at[1..].iter().all(|used| used.1 >= at[0].1), "{at:?}");
    }
}

#[test]
fn the_same_program_has_the_same_places() {
    let (names, uses) = groups();
    let names = strs(&names);
    let first = arrange(&names, &uses, &Places::new());
    assert_eq!(arrange(&names, &uses, &Places::new()), first);
    let again = arrange(&names, &uses, &first);
    assert!(moved(&first, &again) <= 2, "it settles");
    assert_eq!(arrange(&names, &uses, &again), again);
}

#[test]
fn a_new_part_and_one_that_is_gone_move_no_others() {
    let (mut names, mut uses) = groups();
    let first = arrange(&strs(&names), &uses, &Places::new());
    let first = arrange(&strs(&names), &uses, &first);
    names.push("new".to_owned());
    uses.insert((0, 18));
    let more = arrange(&strs(&names), &uses, &first);
    assert_eq!(more.len(), 19);
    assert_eq!(moved(&first, &more), 0);
    names.pop();
    uses.remove(&(0, 18));
    assert_eq!(moved(&first, &arrange(&strs(&names), &uses, &more)), 0);
}

#[test]
fn damaged_places_count_as_none() {
    let (names, uses) = groups();
    let names = strs(&names);
    let fresh = arrange(&names, &uses, &Places::new());
    let same = names.iter().map(|name| ((*name).to_owned(), (1, 1)));
    let same: Places = same.collect();
    assert_eq!(arrange(&names, &uses, &same), fresh);
    for far in [(usize::MAX, 0), (0, usize::MAX), (1000, 1000)] {
        let far = Places::from([("part00".to_owned(), far)]);
        assert_eq!(arrange(&names, &uses, &far), fresh);
    }
}

fn assert_all_swaps_match_full_cost(
    columns: usize,
    rows: usize,
    count: usize,
    uses: &BTreeSet<(usize, usize)>,
) {
    let grid = Grid::new(columns, rows).expect("grid fits within MAX_CELLS");
    let links = Links::new(count, uses);
    let mut at: Vec<usize> = (0..count).map(|n| n * grid.cells() / count).collect();
    let parts = in_cells(&at, grid.cells());
    let near_cells = build_near_cells(&links, &at);
    let unseen: Vec<i64> = (0..count).map(|n| grid.unseen(&links, &at, n)).collect();
    let state = DeltaState {
        unseen: &unseen,
        near_cells: &near_cells,
    };
    let cost_before = grid.cost(&links, &at);
    let mut single_moves = 0_usize;
    let mut two_part_swaps = 0_usize;
    let mut next_unseen = [0_i64; MAX_CELLS];

    for a in 0..count {
        let from = at[a];
        for (to, &b) in parts.iter().enumerate() {
            if from == to || b.is_some_and(|b| b < a) {
                continue;
            }
            let (delta, changed_mask) = grid.swap_delta(
                &links,
                &at,
                &state,
                Swap { a, to, b },
                Some(&mut next_unseen),
            );
            at[a] = to;
            if let Some(b) = b {
                at[b] = from;
                two_part_swaps += 1;
            } else {
                single_moves += 1;
            }
            let cost_after = grid.cost(&links, &at);
            assert_eq!(
                delta,
                cost_after - cost_before,
                "delta mismatch for a={a} ({from}->{to}), b={b:?}"
            );
            for (n, &before_unseen) in unseen.iter().enumerate() {
                let expected = grid.unseen(&links, &at, n);
                let actual = if (changed_mask >> n) & 1 == 1 {
                    next_unseen[n]
                } else {
                    before_unseen
                };
                assert_eq!(
                    actual, expected,
                    "unseen mismatch for part {n} after a={a} ({from}->{to}), b={b:?}"
                );
            }
            at[a] = from;
            if let Some(b) = b {
                at[b] = to;
            }
        }
    }
    assert!(
        single_moves > 0,
        "expected single-part moves to empty cells"
    );
    assert!(two_part_swaps > 0, "expected two-part swaps");
}

#[test]
fn swap_delta_matches_full_cost_for_single_and_two_part_swaps() {
    // Multi-view 6x6 grid (36 cells) with 24 parts, including bidirectional links.
    let mut uses = BTreeSet::new();
    for i in 0..24 {
        uses.insert((i, (i + 1) % 24));
        uses.insert((i, (i + 5) % 24));
        if i % 3 == 0 {
            uses.insert(((i + 1) % 24, i));
        }
    }
    assert_all_swaps_match_full_cost(6, 6, 24, &uses);

    // Single-view 4x4 grid (16 cells) with 12 parts.
    let small_uses: BTreeSet<(usize, usize)> = (0..12)
        .flat_map(|i| [(i, (i + 1) % 12), ((i + 1) % 12, i)])
        .collect();
    assert_all_swaps_match_full_cost(4, 4, 12, &small_uses);
}

#[test]
fn unseen_bits_matches_naive_view_scan_including_dense_star() {
    // 10x12 grid (120 cells): part 0 is linked to 25 other parts, exercising
    // MAX_SEEN capping, boundary views, and SWAR 6-bit lane maxima up to 19.
    let grid = Grid::new(10, 12).expect("120 cells fits within MAX_CELLS");
    let count = 30;
    let uses: BTreeSet<(usize, usize)> = (1..26).map(|n| (0, n)).collect();
    let links = Links::new(count, &uses);
    let at: Vec<usize> = (0..count).map(|n| (n * 4) % 120).collect();

    let (wide, tall) = (VIEW.0.min(10), VIEW.1.min(12));
    let all_views: Vec<u128> = (0..=12 - tall)
        .flat_map(|y| (0..=10 - wide).map(move |x| (x, y)))
        .map(|(x, y)| {
            (y..y + tall)
                .flat_map(|y| (x..x + wide).map(move |x| y * 10 + x))
                .fold(0_u128, |bits, cell| bits | 1_u128 << cell)
        })
        .collect();

    for n in 0..count {
        let mask = links.near_mask[n];
        let expected = if mask == 0 {
            0
        } else {
            let mut bits = 0_u128;
            for_each_bit(mask, |other| bits |= 1_u128 << at[other]);
            let seen = all_views
                .iter()
                .filter(|&&view| (view >> at[n]) & 1 == 1)
                .map(|&view| (view & bits).count_ones())
                .max()
                .unwrap_or(0);
            let most = (mask.count_ones() as usize).min(VIEW.0 * VIEW.1 - 1);
            -(i64::from(seen) * UNSEEN / signed(most))
        };
        assert_eq!(grid.unseen(&links, &at, n), expected, "part {n}");
    }
}

#[test]
fn arrange_preserves_exact_deterministic_layout_on_fixed_graph() {
    let (names, uses) = groups();
    let parts = strs(&names);
    let cold = arrange(&parts, &uses, &Places::new());
    let warm = arrange(&parts, &uses, &cold);

    // Deterministic repeatability and stability on a multi-view 25-part graph.
    let big_names: Vec<String> = (0..25).map(|n| format!("m{n:02}")).collect();
    let big_parts = strs(&big_names);
    let big_uses: BTreeSet<(usize, usize)> = (0..25)
        .flat_map(|i| [(i, (i + 1) % 25), (i, (i + 6) % 25)])
        .collect();
    let big_cold = arrange(&big_parts, &big_uses, &Places::new());
    assert_eq!(arrange(&big_parts, &big_uses, &Places::new()), big_cold);
    let big_warm = arrange(&big_parts, &big_uses, &big_cold);
    assert_eq!(arrange(&big_parts, &big_uses, &big_cold), big_warm);

    // Groups layout keeps every part in its exact cell on re-run and stays settled.
    assert_eq!(arrange(&parts, &uses, &Places::new()), cold);
    assert_eq!(arrange(&parts, &uses, &warm), warm);
}
