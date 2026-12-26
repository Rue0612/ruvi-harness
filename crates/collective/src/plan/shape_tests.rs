use super::check_tests::example;
use super::{Plan, Size, TeamSize};

/// A plan of pieces `a`, `b`… with these sizes, each after the pieces at
/// these places.
fn plan(pieces: &[(Size, &[usize])]) -> Plan {
    let mut plan = example();
    let piece = plan.pieces[0].clone();
    let id = |at: usize| format!("piece-{at}");
    plan.pieces = (0..)
        .zip(pieces)
        .map(|(at, (size, after))| {
            let mut piece = piece.clone();
            piece.id = id(at);
            piece.size = *size;
            piece.after = after.iter().map(|at| id(*at)).collect();
            piece
        })
        .collect();
    plan
}

fn fits(pieces: &[(Size, &[usize])]) -> (usize, TeamSize) {
    let shape = plan(pieces).shape();
    (shape.at_once, shape.fits)
}

#[test]
fn one_piece_or_steps_in_a_row_are_for_one_agent() {
    use Size::{Large, Small};
    assert_eq!(fits(&[(Large, &[])]), (1, TeamSize::OneAgent));
    let row: &[(Size, &[usize])] = &[(Large, &[]), (Large, &[0]), (Small, &[1])];
    assert_eq!(fits(row), (1, TeamSize::OneAgent));
}

#[test]
fn one_large_piece_with_small_ones_is_for_one_agent() {
    use Size::{Large, Small};
    let shape = plan(&[(Large, &[]), (Small, &[])]).shape();
    assert_eq!(shape.at_once, 2);
    assert_eq!(shape.speedup_percent, 125);
    assert_eq!(shape.fits, TeamSize::OneAgent);
}

#[test]
fn pieces_at_the_same_time_are_for_a_team() {
    use Size::Medium;
    let two: &[(Size, &[usize])] = &[(Medium, &[]), (Medium, &[])];
    assert_eq!(fits(two), (2, TeamSize::OneTeam));
    assert_eq!(
        fits(&[(Medium, &[] as &[usize]); 4]),
        (4, TeamSize::OneTeam)
    );
    assert_eq!(
        fits(&[(Medium, &[] as &[usize]); 5]),
        (5, TeamSize::SeveralTeams)
    );
}

#[test]
fn the_order_in_the_plan_does_not_matter() {
    use Size::Medium;
    // The last piece goes first.
    let shape = plan(&[(Medium, &[1]), (Medium, &[2]), (Medium, &[])]).shape();
    assert_eq!((shape.at_once, shape.speedup_percent), (1, 100));
}

#[test]
fn a_needed_contract_does_not_make_a_piece_wait() {
    // `show-tokens` starts from the signature: 3 of work in the time of 2.
    let shape = example().shape();
    assert_eq!((shape.at_once, shape.speedup_percent), (2, 150));
    assert_eq!(shape.fits, TeamSize::OneTeam);
}
