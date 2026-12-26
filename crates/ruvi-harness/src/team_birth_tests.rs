use super::*;

/// The places of the cards of `lines`, and `more`.
fn all(lines: &[Line], more: &[Slot]) -> Vec<Slot> {
    let mine = lines
        .iter()
        .flat_map(|(goal, teams)| teams.iter().chain([goal]));
    let mut cards: Vec<Slot> = mine.chain(more).copied().collect();
    cards.sort_unstable();
    cards.dedup();
    cards
}

#[test]
fn a_line_goes_round_the_cards_in_its_way() {
    // The project stands between the two teams of this goal.
    let lines = [((1, 0), vec![(-1, 0)])];
    assert_eq!(judge(&all(&lines, &[]), &lines).0, 0);
}

#[test]
fn a_goal_whose_line_would_cross_is_counted() {
    // Each goal links the two teams across from each other: they must cross.
    let lines = [
        ((1, -1), vec![(0, -1), (0, 1)]),
        ((1, 1), vec![(1, 0), (-1, 0)]),
        ((-1, -1), vec![(0, 1), (1, 0)]),
        ((-1, 1), vec![(0, -1), (-1, 0)]),
    ];
    assert!(judge(&all(&lines, &[]), &lines).0 > 0);
}

#[test]
fn a_new_card_takes_a_free_place_that_hides_no_line() {
    let teams = [(0, -1), (1, 0), (0, 1), (-1, 0)];
    let lines = [((1, -1), vec![(0, -1), (1, 0)])];
    let cards = all(&lines, &teams);
    let new = [(0, 1), (-1, 0)];
    let at = pick(&cards, &lines, &new).unwrap();
    assert!(!cards.contains(&at) && at != (0, 0), "{at:?}");
    let mut after = lines.to_vec();
    after.push((at, new.to_vec()));
    assert_eq!(judge(&all(&after, &teams), &after).0, 0);
    assert_eq!(at, (-1, 1), "next to both its teams");
}

#[test]
fn a_team_alone_takes_the_nearest_free_place() {
    assert_eq!(pick(&[], &[], &[]), Some((0, -1)));
    assert_eq!(pick(&[(0, -1)], &[], &[]), Some((1, 0)));
}
