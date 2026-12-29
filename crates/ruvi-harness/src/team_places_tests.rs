use super::*;

fn want(id: &str, prefers: &[Slot]) -> (String, Vec<Slot>) {
    (id.to_owned(), prefers.to_vec())
}

#[test]
fn every_number_has_a_place_of_its_own() {
    let all: BTreeSet<_> = nearest().collect();
    assert_eq!(all.len(), nearest().count());
    assert!(!all.contains(&(0, 0)), "the middle is taken");
    assert_eq!((slot(1), slot(9)), ((0, -1), (1, -2)));
}

/// You learn where a card is, so nothing that comes or goes moves it.
#[test]
fn a_card_stays_when_others_come_and_go() {
    let mut places = Places::default();
    let first = places.give(&[want("a", &[slot(1)]), want("b", &[slot(2)])]);
    places.keep(&BTreeSet::from(["b"]));
    let then = places.give(&[want("c", &[slot(2)]), want("b", &[slot(1)])]);
    assert_eq!(then["b"], first["b"]);
    assert_eq!(then["c"], slot(1), "the nearest free place");
}

#[test]
fn the_card_you_came_from_is_across_the_middle() {
    assert_eq!(across((1, -3)), (-1, 1));
    assert_eq!(across((0, -1)), (0, 1));
    assert_eq!((beyond((-1, 1)), beyond((0, -1))), ((-2, 1), (0, -2)));
}

#[test]
fn numbers_take_the_places_nearest_to_the_middle_first() {
    let places: Vec<_> = (1..=13).map(slot).collect();
    assert_eq!(places[..4], [(0, -1), (1, 0), (0, 1), (-1, 0)]);
    assert_eq!(places[8..], [(1, -2), (1, 2), (-1, -2), (-1, 2), (1, -3)]);
}

#[test]
fn number_of_inverts_slot_for_every_place_and_matches_linear_scan() {
    for number in 1..=MAX_PLACE {
        assert_eq!(number_of(slot(number)), Some(number), "place {number}");
    }
    for column in -2..=2 {
        for row in -70..=70 {
            let place = (column, row);
            let linear = (1..=MAX_PLACE).find(|&n| slot(n) == place);
            assert_eq!(number_of(place), linear, "slot {place:?}");
        }
    }
}
