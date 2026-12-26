//! The fewest paths that give each file to its area: whole directories, and
//! the files in them that are of another one. The closest path wins, as in
//! [`Areas::of`](crate::team::areas::Areas::of).

use std::collections::BTreeMap;

use super::links::SEPARATOR;
use crate::plan::Item;
use crate::team::areas::MAX_PATHS;

/// An area takes a directory when more than one in this many of the files in
/// it are its own. The next ones are for an area with too many paths.
const TAKES_ONE_IN: [usize; 3] = [2, 3, 4];

/// A file or a directory of the project.
#[derive(Default)]
struct Node<'a> {
    inside: BTreeMap<&'a str, Self>,
    /// The area of a file.
    area: Option<usize>,
    /// The area that may take the directory.
    taker: Option<usize>,
    /// Whether all the files of areas are in one entry of the directory.
    single: bool,
    /// The paths needed from here down, when the directory around it is of
    /// each area, and last when it is of none.
    costs: Vec<usize>,
}

/// The paths of each of `count` areas, given the area of each file.
pub fn paths(files: &[(&Item, Option<usize>)], count: usize) -> Vec<Vec<Item>> {
    let mut root = Node::default();
    for (item, area) in files {
        let parts = item.path().split(SEPARATOR);
        let node = parts.fold(&mut root, |node, part| node.inside.entry(part).or_default());
        node.area = *area;
    }
    let mut found = vec![Vec::new(); count];
    for one_in in TAKES_ONE_IN {
        root.weigh(count, one_in);
        // The root has no path, so nobody can take it.
        root.taker = None;
        found = vec![Vec::new(); count];
        root.collect("", count, &mut found);
        if found.iter().all(|paths| paths.len() <= MAX_PATHS) {
            break;
        }
    }
    for paths in &mut found {
        paths.truncate(MAX_PATHS);
    }
    found
}

impl Node<'_> {
    /// Finds the taker and the costs from here down. Returns how many files
    /// each area has here.
    fn weigh(&mut self, count: usize, one_in: usize) -> BTreeMap<usize, usize> {
        if self.inside.is_empty() {
            let cost = |around| usize::from(self.area.is_some_and(|area| area != around));
            self.costs = (0..=count).map(cost).collect();
            return self.area.map(|area| (area, 1)).into_iter().collect();
        }
        let mut files: BTreeMap<usize, usize> = BTreeMap::new();
        let mut entries = 0;
        for node in self.inside.values_mut() {
            let more = node.weigh(count, one_in);
            entries += usize::from(!more.is_empty());
            for (area, more) in more {
                *files.entry(area).or_default() += more;
            }
        }
        self.single = entries == 1;
        let total: usize = files.values().sum();
        // The first area is the largest, so it wins a draw.
        let most = files.iter().rev().max_by_key(|(_, count)| **count);
        self.taker = most
            .filter(|(_, own)| **own * one_in > total)
            .map(|(area, _)| *area);
        let cost = |around| match self.better_taker(around) {
            Some(taker) => 1 + self.cost_inside(taker),
            None => self.cost_inside(around),
        };
        self.costs = (0..=count).map(cost).collect();
        files
    }

    fn cost_inside(&self, around: usize) -> usize {
        self.inside.values().map(|node| node.costs[around]).sum()
    }

    /// Adds the paths from here down, in a directory of the area `around`.
    fn collect(&self, path: &str, around: usize, found: &mut [Vec<Item>]) {
        let mut own = around;
        if let Some(area) = self.area.or_else(|| self.better_taker(around))
            && area != around
        {
            // Every path here is a part of one that was read before.
            found[area].extend(Item::parse(path));
            own = area;
        }
        for (name, node) in &self.inside {
            let inner = if path.is_empty() {
                (*name).to_owned()
            } else {
                format!("{path}{SEPARATOR}{name}")
            };
            node.collect(&inner, own, found);
        }
    }

    /// The taker, when that saves paths over leaving the directory to
    /// `around`. When it saves none, `crates/chat` is still better than
    /// `crates/chat/src`, so that its tests go with it.
    fn better_taker(&self, around: usize) -> Option<usize> {
        let better = |&taker: &usize| {
            let taken = self.cost_inside(taker) + 1;
            let left = self.cost_inside(around);
            taken < left || (self.single && taken == left)
        };
        self.taker.filter(better)
    }
}
