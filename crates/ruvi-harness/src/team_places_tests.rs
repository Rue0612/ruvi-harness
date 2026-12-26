use super::slot;

#[test]
fn numbers_take_the_places_nearest_to_the_middle_first() {
    let places: Vec<_> = (1..=13).map(slot).collect();
    assert_eq!(places[..4], [(0, -1), (1, 0), (0, 1), (-1, 0)]);
    assert_eq!(places[8..], [(1, -2), (1, 2), (-1, -2), (-1, 2), (1, -3)]);
}
