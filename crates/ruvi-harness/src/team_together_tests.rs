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
