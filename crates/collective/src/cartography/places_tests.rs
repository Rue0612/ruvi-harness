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
