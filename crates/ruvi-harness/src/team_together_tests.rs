use std::collections::BTreeSet;

use super::*;

fn ids(them: &[&str]) -> Vec<String> {
    them.iter().map(|id| (*id).to_owned()).collect()
}

#[test]
fn a_goal_and_its_new_teams_are_placed_with_short_clear_lines() {
    let mut board = Board::default();
    let at = board.add_goal(&ids(&["a", "b"])).unwrap();
    assert_eq!(board.teams.len(), 2);
    assert!(board.seconds() < 1.0, "{at:?} {:?}", board.teams);
}

#[test]
fn nothing_placed_already_moves_and_no_card_shares_a_place() {
    let mut board = Board::default();
    let mut before = BTreeMap::new();
    let mut goals = Vec::new();
    let pairs = [["a", "b"], ["b", "c"], ["a", "d"], ["d", "e"], ["f", "b"]];
    for pair in pairs {
        goals.push(board.add_goal(&ids(&pair)).unwrap());
        for (team, at) in &board.teams {
            assert_eq!(before.get(team).unwrap_or(at), at, "{team} moved");
        }
        before.clone_from(&board.teams);
    }
    let cards: BTreeSet<Slot> = board.teams.values().chain(&goals).copied().collect();
    assert_eq!(cards.len(), board.teams.len() + goals.len());
}

#[test]
fn a_new_team_takes_no_place_of_another_card() {
    let held: BTreeSet<Slot> = [(0, -1), (1, 0), (0, 1), (-1, 0), (1, -1)].into();
    let mut board = Board {
        others: held.clone(),
        ..Board::default()
    };
    let goal = board.add_goal(&ids(&["a", "b"])).unwrap();
    for at in board.teams.values().chain([&goal]) {
        assert!(!held.contains(at), "{at:?}");
    }
}

#[test]
fn a_goal_of_many_new_teams_places_them_all() {
    let mut board = Board::default();
    board.add_goal(&ids(&["a", "b", "c", "d", "e"])).unwrap();
    assert_eq!(board.teams.len(), 5);
}

/// Goals come and go over eleven teams: there is room for every card near the
/// middle, so none goes where the screen doesn't reach.
#[test]
fn no_card_goes_far_from_the_middle_while_there_is_room() {
    let mut seed = 1_u64;
    let mut random = move |below: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) % below
    };
    for history in 0..40 {
        let mut board = Board::default();
        for step in 0..30 {
            if board.goals.len() > 5 {
                let gone = random(board.goals.len() as u64);
                board.goals.remove(usize::try_from(gone).unwrap());
            }
            let first = random(11);
            let second = (first + 1 + random(10)) % 11;
            board.add_goal(&ids(&[&format!("t{first}"), &format!("t{second}")]));
            let goals = board.goals.iter().map(|goal| &goal.1);
            for at in board.teams.values().chain(goals) {
                assert!(at.1.abs() <= 4, "history {history}, step {step}: {at:?}");
            }
        }
    }
}

/// With every place up to four rows taken, a new card still gets one, just
/// further out.
#[test]
fn a_card_goes_further_out_when_the_near_places_are_taken() {
    let near = (-4..=4).flat_map(|row| [-1, 0, 1].map(|column| (column, row)));
    let mut full = Board {
        others: near.filter(|&at| at != (0, 0)).collect(),
        ..Board::default()
    };
    let mut board = full.clone();
    let goal = board.add_goal(&ids(&["a", "b"])).expect("a goal place");
    for at in board.teams.values().chain([&goal]) {
        assert!((5..=7).contains(&at.1.abs()), "{at:?}");
    }
    assert_eq!(board.teams.len(), 2);
    let alone = full.add_team("c", &[]).expect("a team place");
    assert_eq!(alone.1.abs(), 5);
}

#[test]
fn multi_goal_add_goal_and_tidied_match_golden_placements() {
    let mut board = Board::default();
    for goal in [
        ["t0", "t1", "t2"],
        ["t1", "t2", "t3"],
        ["t2", "t3", "t4"],
        ["t3", "t4", "t5"],
        ["t4", "t5", "t0"],
        ["t5", "t0", "t1"],
    ] {
        board.add_goal(&ids(&goal)).unwrap();
    }
    let added = board.add_goal(&ids(&["t6", "t7", "t8"]));
    assert_eq!(added, Some((1, -3)));
    let expected_teams: BTreeMap<String, Slot> = [
        ("t0", (0, -1)),
        ("t1", (-1, 0)),
        ("t2", (-1, -2)),
        ("t3", (0, 1)),
        ("t4", (1, 2)),
        ("t5", (-1, 2)),
        ("t6", (1, -2)),
        ("t7", (-1, -3)),
        ("t8", (1, -4)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    assert_eq!(board.teams, expected_teams);

    let mut twelve = Board::default();
    for goal in [
        ["t0", "t1", "t2"],
        ["t1", "t2", "t3"],
        ["t2", "t3", "t4"],
        ["t3", "t4", "t5"],
        ["t4", "t5", "t6"],
        ["t5", "t6", "t7"],
        ["t6", "t7", "t8"],
        ["t7", "t8", "t9"],
        ["t8", "t9", "t0"],
        ["t9", "t0", "t1"],
        ["t0", "t3", "t6"],
        ["t1", "t4", "t7"],
    ] {
        twelve.add_goal(&ids(&goal)).unwrap();
    }
    let expected_goals = vec![
        (-1, -1),
        (-1, 1),
        (1, 1),
        (0, 2),
        (1, 3),
        (-1, 4),
        (1, -1),
        (1, -2),
        (0, -2),
        (1, -4),
        (-1, -4),
        (-1, -3),
    ];
    let goal_slots: Vec<Slot> = twelve.goals.iter().map(|g| g.1).collect();
    assert_eq!(goal_slots, expected_goals);

    let tidied = twelve.tidied();
    assert_eq!(tidied.teams["t1"], (-1, -2));
    assert_eq!(tidied.teams["t2"], (-1, 0));
    let tidied_goals: Vec<Slot> = tidied.goals.iter().map(|g| g.1).collect();
    assert_eq!(tidied_goals, expected_goals);
}
