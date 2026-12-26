use std::path::PathBuf;

use super::*;
use crate::team_places::slot;
use crate::team_together::Board;

/// A board with a goal of teams `a` and `b` at the given places.
fn tidy(a: Slot, b: Slot, goal: Slot) -> Tidy {
    let mut board = Board::default();
    board.teams.insert("a".to_owned(), a);
    board.teams.insert("b".to_owned(), b);
    board.busy.extend(["a".to_owned(), "b".to_owned()]);
    board
        .goals
        .push((vec!["a".to_owned(), "b".to_owned()], goal));
    Tidy {
        root: PathBuf::from("/p"),
        board,
        goals: vec!["g".to_owned()],
    }
}

#[test]
fn a_map_with_long_lines_moves_a_card_and_says_how_to_put_it_back() {
    let messy = tidy((-1, -2), (1, 2), (-1, 3));
    let (moved, back) = messy.moves().unwrap();
    assert!(moved.teams.len() + moved.goals.len() >= 1);
    assert_eq!(moved.teams.len(), back.teams.len());
    assert_eq!(moved.goals.len(), back.goals.len());
    let was = |id: &String| number_of(messy.board.teams[id]).unwrap();
    for (id, &number) in &back.teams {
        assert_eq!(number, was(id));
    }
}

#[test]
fn a_tidy_map_stays_as_it_is() {
    assert!(tidy((0, -1), (-1, 0), (-1, -1)).moves().is_none());
}

#[test]
fn no_card_goes_to_the_place_of_an_idle_team_or_of_another_card() {
    let mut messy = tidy((-1, -2), (1, 2), (-1, 3));
    messy.board.teams.insert("idle".to_owned(), (0, 1));
    messy.board.others.extend([(1, 0), (-1, 0), (0, -1)]);
    let kept = [(0, 1), (1, 0), (-1, 0), (0, -1)];
    let (moved, _) = messy.moves().unwrap();
    let numbers = moved.teams.values().chain(moved.goals.values());
    for &number in numbers {
        assert!(!kept.contains(&slot(number)), "{moved:?}");
    }
    assert!(!moved.teams.contains_key("idle"));
}

/// A card that goes further out would leave the screen.
#[test]
fn no_card_goes_further_from_the_middle_than_the_map_reaches() {
    let mut messy = tidy((-1, -2), (1, 2), (-1, 3));
    messy.board.others.extend([(0, -1), (0, 1)]);
    let (moved, _) = messy.moves().unwrap();
    for &number in moved.teams.values().chain(moved.goals.values()) {
        assert!(slot(number).1.abs() <= 3, "{moved:?}");
    }
}
