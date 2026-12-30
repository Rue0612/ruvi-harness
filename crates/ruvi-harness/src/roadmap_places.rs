//! Where the tasks that need each other go on the map of their stage: to the
//! right, each after the ones it needs, so the links read from left to right.
//! Ruvi finds a place for the other tasks by itself.

use std::collections::{BTreeMap, BTreeSet};

/// A column and a row, counted from the stage in the middle.
pub type Slot = (i16, i16);

/// The furthest a card can be from the middle: Ruvi refuses more.
const FURTHEST: i16 = 64;

/// The places of the tasks of one stage that need each other. `needs` has
/// what each task of the stage needs in the same stage, in their order.
pub fn places(needs: &BTreeMap<usize, BTreeSet<usize>>) -> BTreeMap<usize, Slot> {
    let needed: BTreeSet<usize> = needs.values().flatten().copied().collect();
    let linked = needs.keys().copied();
    let linked = linked.filter(|task| needed.contains(task) || !needs[task].is_empty());
    // In rising order, so a task comes after the ones it needs.
    let mut columns: BTreeMap<i16, Vec<usize>> = BTreeMap::new();
    let depths = depths(needs);
    for task in linked {
        columns.entry(depths[&task]).or_default().push(task);
    }
    let mut found = BTreeMap::new();
    for (column, tasks) in columns.into_iter().take_while(|(at, _)| *at <= FURTHEST) {
        let mut taken = BTreeSet::new();
        for task in tasks {
            // Beside the furthest one it needs, which is the one just before.
            let before = needs[&task].iter().max_by_key(|need| depths[need]);
            let beside = before.and_then(|need| found.get(need));
            let wanted = beside.map_or(0, |(_, row): &Slot| *row);
            if let Some(row) = free_row(wanted, &taken) {
                taken.insert(row);
                found.insert(task, (column, row));
            }
        }
    }
    found
}

/// The free row nearest to `wanted`, the lower one first.
fn free_row(wanted: i16, taken: &BTreeSet<i16>) -> Option<i16> {
    let near = (0..=2 * FURTHEST).flat_map(|far| [wanted + far, wanted - far]);
    let mut near = near.filter(|row| row.abs() <= FURTHEST);
    near.find(|row| !taken.contains(row))
}

/// The column of each task: 1, or one more than the furthest it needs.
fn depths(needs: &BTreeMap<usize, BTreeSet<usize>>) -> BTreeMap<usize, i16> {
    let mut depths: BTreeMap<usize, i16> = needs.keys().map(|task| (*task, 1)).collect();
    // The daemon refuses a circle. Even so, this ends.
    for _ in needs {
        let mut changed = false;
        for (task, needs) in needs {
            let furthest = needs.iter().filter_map(|need| depths.get(need)).max();
            let depth = furthest.map_or(1, |depth| depth.saturating_add(1));
            changed |= depths.insert(*task, depth) != Some(depth);
        }
        if !changed {
            break;
        }
    }
    depths
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(needs: &[&[usize]]) -> BTreeMap<usize, Slot> {
        let needs = needs.iter().map(|needs| needs.iter().copied().collect());
        places(&needs.enumerate().collect())
    }

    #[test]
    fn a_task_goes_after_the_ones_it_needs() {
        // 2 needs 1, 3 needs 2 and 4, and 0 has no links.
        let found = of(&[&[], &[], &[1], &[2, 4], &[]]);
        let expected = [(1, (1, 0)), (2, (2, 0)), (3, (3, 0)), (4, (1, 1))];
        assert_eq!(found, expected.into());
    }

    #[test]
    fn two_that_need_the_same_are_one_over_the_other() {
        let found = of(&[&[], &[0], &[0], &[0]]);
        assert_eq!([found[&1], found[&2], found[&3]], [(2, 0), (2, 1), (2, -1)]);
    }

    /// Ruvi refuses a whole map with one card that is too far.
    #[test]
    fn no_place_is_too_far_and_a_circle_ends() {
        let chain: Vec<Vec<usize>> = (0..300usize)
            .map(|n| n.checked_sub(1).into_iter().collect())
            .collect();
        let chain: Vec<&[usize]> = chain.iter().map(Vec::as_slice).collect();
        assert_eq!(of(&chain).len(), 64);
        let wide: Vec<&[usize]> = std::iter::once(&[] as &[usize])
            .chain(std::iter::repeat_n(&[0][..], 300))
            .collect();
        assert!(of(&wide).values().all(|(_, row)| row.abs() <= FURTHEST));
        of(&[&[1], &[0]]);
    }
}
