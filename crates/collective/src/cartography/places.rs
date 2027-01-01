//! Where each part of a program is on its map: a grid in which the parts a
//! user looks at together are close enough to be on the screen together.
//!
//! The same parts and links always give the same places. Parts that already
//! have one keep it, unless another place is much better, so that the map a
//! user knows doesn't change with every commit.

use std::collections::{BTreeMap, BTreeSet};

/// The column and row of each part, from 0.
pub type Places = BTreeMap<String, (usize, usize)>;

/// Cards that a common terminal shows whole, beside and under each other.
const VIEW: (usize, usize) = (4, 5);
/// The most cells the search takes: one bit for each. A larger program has
/// its parts in the order of [`by_use`].
const MAX_CELLS: usize = 128;
/// What a part costs whose linked parts are all off the screen, in the view
/// that shows the most of them.
const UNSEEN: i64 = 1000;
/// What a link costs for each cell between its two parts.
const LONG: i64 = 50;
/// What it costs to have a part under one it uses, or beside it. Two that
/// use each other can't be over each other, so they cost neither.
const UP: i64 = 300;
const BESIDE: i64 = 200;
/// Tries to find a better place, from each of the starts.
const TRIES: usize = 200_000;
const STARTS: u64 = 4;
/// The largest loss a try may be kept with at first, as a share of
/// [`UNSEEN`] in hundredths. It gets smaller until none is.
const LOSS: i64 = 35;
/// What a part has to gain to leave the place the user knows it at.
const WORTH_MOVING: i64 = 200;

/// The parts and who uses whom, by their place in the list.
struct Links {
    /// For each part, its links: from, to, and whether it goes both ways.
    of: Vec<Vec<(usize, usize, bool)>>,
    /// For each part, those it is linked to.
    near: Vec<Vec<usize>>,
}

impl Links {
    fn new(count: usize, uses: &BTreeSet<(usize, usize)>) -> Self {
        let mut of = vec![Vec::new(); count];
        let mut near = vec![BTreeSet::new(); count];
        for &(from, to) in uses.iter().filter(|(from, to)| from != to) {
            let link = (from, to, uses.contains(&(to, from)));
            of[from].push(link);
            of[to].push(link);
            near[from].insert(to);
            near[to].insert(from);
        }
        let near = near.into_iter().map(|near| near.into_iter().collect());
        Self {
            of,
            near: near.collect(),
        }
    }
}

/// The cells of the map.
struct Grid {
    columns: usize,
    rows: usize,
    /// For each cell, the views that show it, a bit for each cell in one.
    views: Vec<Vec<u128>>,
}

impl Grid {
    /// `None` when it has too many cells.
    fn new(columns: usize, rows: usize) -> Option<Self> {
        let cells = columns * rows;
        if cells > MAX_CELLS {
            return None;
        }
        let (wide, tall) = (VIEW.0.min(columns), VIEW.1.min(rows));
        let starts = (0..=rows - tall).flat_map(|y| (0..=columns - wide).map(move |x| (x, y)));
        let view = |(x, y): (usize, usize)| {
            let in_it = (y..y + tall).flat_map(|y| (x..x + wide).map(move |x| y * columns + x));
            in_it.fold(0_u128, |bits, cell| bits | 1 << cell)
        };
        let all: Vec<u128> = starts.map(view).collect();
        let of = |cell: usize| {
            all.iter()
                .copied()
                .filter(|bits| bits >> cell & 1 == 1)
                .collect()
        };
        Some(Self {
            columns,
            rows,
            views: (0..cells).map(of).collect(),
        })
    }

    fn cells(&self) -> usize {
        self.columns * self.rows
    }

    /// What it costs that the best view of part `n` leaves some of those it
    /// is linked to out. `at` has the cell of each part.
    fn unseen(&self, links: &Links, at: &[usize], n: usize) -> i64 {
        let near = &links.near[n];
        if near.is_empty() {
            return 0;
        }
        let bits = near
            .iter()
            .fold(0_u128, |bits, &other| bits | 1 << at[other]);
        let views = self.views[at[n]].iter();
        let seen = views.map(|view| (view & bits).count_ones()).max();
        let most = near.len().min(VIEW.0 * VIEW.1 - 1);
        -(i64::from(seen.unwrap_or(0)) * UNSEEN / signed(most))
    }

    fn link(&self, at: &[usize], (from, to, both): (usize, usize, bool)) -> i64 {
        let cell = |n: usize| (at[n] % self.columns, at[n] / self.columns);
        let (from, to) = (cell(from), cell(to));
        let far = signed(from.0.abs_diff(to.0) + from.1.abs_diff(to.1)) * LONG;
        far + match from.1.cmp(&to.1) {
            _ if both => 0,
            std::cmp::Ordering::Less => 0,
            std::cmp::Ordering::Equal => BESIDE,
            std::cmp::Ordering::Greater => UP,
        }
    }

    /// What the links of `a`, and of `b` when there is one, cost.
    fn links_of(&self, links: &Links, at: &[usize], a: usize, b: Option<usize>) -> i64 {
        let of_a = links.of[a].iter();
        let of_b = b.into_iter().flat_map(|b| &links.of[b]);
        let of_b = of_b.filter(|(from, to, _)| *from != a && *to != a);
        of_a.chain(of_b).map(|link| self.link(at, *link)).sum()
    }

    /// What all of it costs.
    fn cost(&self, links: &Links, at: &[usize]) -> i64 {
        let of_part = |n: usize| {
            // Each link is in the lists of both its parts.
            let mine = links.of[n].iter().filter(|(from, ..)| *from == n);
            let mine: i64 = mine.map(|link| self.link(at, *link)).sum();
            mine + self.unseen(links, at, n)
        };
        (0..at.len()).map(of_part).sum()
    }
}

fn signed(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// The same numbers on every machine (xorshift).
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        // The high bits are the good ones.
        let most = u64::try_from(most.max(1)).unwrap_or(1);
        usize::try_from((self.0 >> 20) % most).unwrap_or(0)
    }
}

/// The parts, those that use the most others and are used the least first.
fn by_use(links: &Links) -> Vec<usize> {
    let mut order: Vec<usize> = (0..links.of.len()).collect();
    order.sort_by_key(|&n| {
        let users = links.of[n].iter().filter(|(_, to, _)| *to == n).count();
        (2 * signed(users) - signed(links.of[n].len()), n)
    });
    order
}

/// Which part is in each cell.
fn in_cells(at: &[usize], cells: usize) -> Vec<Option<usize>> {
    let mut parts = vec![None; cells];
    for (n, &cell) in at.iter().enumerate() {
        parts[cell] = Some(n);
    }
    parts
}

/// The cells of parts with no place yet, and what they cost: starts by use,
/// then swaps two cells while that is better, and at first also when it is a
/// little worse.
fn search(links: &Links, grid: &Grid, start: u64) -> (i64, Vec<usize>) {
    let count = links.of.len();
    let mut at = vec![0; count];
    for (place, n) in by_use(links).into_iter().enumerate() {
        at[n] = place * grid.cells() / count;
    }
    let mut parts = in_cells(&at, grid.cells());
    let mut numbers = Numbers(start.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut unseen: Vec<i64> = (0..count).map(|n| grid.unseen(links, &at, n)).collect();
    let mut now = grid.cost(links, &at);
    let mut best = (now, at.clone());
    for left in (1..=TRIES).rev() {
        let (a, to) = (numbers.below(count), numbers.below(grid.cells()));
        let from = at[a];
        if from == to {
            continue;
        }
        let b = parts[to];
        let before = grid.links_of(links, &at, a, b);
        at[a] = to;
        if let Some(b) = b {
            at[b] = from;
        }
        let mut change = grid.links_of(links, &at, a, b) - before;
        let mut near: Vec<usize> = [Some(a), b].into_iter().flatten().collect();
        near.extend(near.clone().iter().flat_map(|&n| &links.near[n]));
        near.sort_unstable();
        near.dedup();
        let seen = near.into_iter().map(|n| (n, grid.unseen(links, &at, n)));
        let seen: Vec<_> = seen.collect();
        change += seen.iter().map(|(n, cost)| cost - unseen[*n]).sum::<i64>();
        let (left, all) = (signed(left), signed(TRIES));
        let loss = UNSEEN * left / all * left / all * LOSS / 100;
        let allowed = numbers.below(usize::try_from(loss + 1).unwrap_or(1));
        if change <= 0 || change < signed(allowed) {
            now += change;
            (parts[from], parts[to]) = (b, Some(a));
            for (n, cost) in seen {
                unseen[n] = cost;
            }
            if now < best.0 {
                best = (now, at.clone());
            }
        } else {
            at[a] = from;
            if let Some(b) = b {
                at[b] = to;
            }
        }
    }
    best
}

/// The free cell where part `n` costs the least. Only links to parts that
/// have a cell count.
fn free_cell(links: &Links, grid: &Grid, at: &mut [usize], n: usize) -> usize {
    let taken: BTreeSet<usize> = at.iter().copied().collect();
    let free = (0..grid.cells()).filter(|cell| !taken.contains(cell));
    let placed = |link: &&(usize, usize, bool)| {
        let other = if link.0 == n { link.1 } else { link.0 };
        at[other] != usize::MAX
    };
    let mine: Vec<_> = links.of[n].iter().filter(placed).copied().collect();
    let mut cost = |cell: usize| {
        at[n] = cell;
        mine.iter().map(|link| grid.link(at, *link)).sum::<i64>()
    };
    let best = free.min_by_key(|cell| (cost(*cell), *cell));
    best.unwrap_or(0)
}

/// The best swap of two cells, when it gains enough for each part it moves.
fn worth_moving(links: &Links, grid: &Grid, at: &mut [usize]) -> Option<(usize, usize)> {
    let parts = in_cells(at, grid.cells());
    let now = grid.cost(links, at);
    let mut best = (0, None);
    for a in 0..at.len() {
        for (to, b) in parts.iter().enumerate() {
            let from = at[a];
            if from == to || b.is_some_and(|b| b < a) {
                continue;
            }
            at[a] = to;
            let mut least = WORTH_MOVING;
            if let Some(b) = *b {
                (at[b], least) = (from, 2 * WORTH_MOVING);
            }
            let gain = now - grid.cost(links, at) - least;
            if gain > best.0 {
                best = (gain, Some((a, to)));
            }
            at[a] = from;
            if let Some(b) = *b {
                at[b] = to;
            }
        }
    }
    best.1
}

/// Puts the parts that are new beside those they are linked to, and moves
/// only what gains a lot.
fn keep(links: &Links, grid: &Grid, known: &[Option<usize>]) -> Vec<usize> {
    let known = known.iter().map(|cell| cell.unwrap_or(usize::MAX));
    let mut at: Vec<usize> = known.collect();
    for n in 0..at.len() {
        if at[n] == usize::MAX {
            at[n] = free_cell(links, grid, &mut at, n);
        }
    }
    // Each round costs less than the one before, so it ends.
    while let Some((a, to)) = worth_moving(links, grid, &mut at) {
        let from = at[a];
        if let Some(b) = at.iter().position(|cell| *cell == to) {
            at[b] = from;
        }
        at[a] = to;
    }
    at
}

/// The cells of a program too large for the search.
fn in_order(links: &Links) -> Vec<usize> {
    let mut at = vec![0; links.of.len()];
    for (cell, n) in by_use(links).into_iter().enumerate() {
        at[n] = cell;
    }
    at
}

/// The columns and rows of the map a user knows, with room for all of
/// `parts`, and the cell of each that has one. `None` when it has none of
/// them, or `before` is not what this module wrote.
fn known(parts: &[&str], before: &Places) -> Option<(usize, usize, Vec<Option<usize>>)> {
    let old = parts.iter().map(|name| before.get(*name).copied());
    let old: Vec<Option<(usize, usize)>> = old.collect();
    let columns = before
        .values()
        .map(|(column, _)| column.saturating_add(1))
        .max()?;
    let taken: BTreeSet<_> = old.iter().flatten().copied().collect();
    let rows = taken.iter().map(|(_, row)| row.saturating_add(1)).max()?;
    let is_sound = taken.len() == old.iter().flatten().count();
    let rows = rows.max(parts.len().div_ceil(columns));
    if !is_sound
        || columns
            .checked_mul(rows)
            .is_none_or(|cells| cells > MAX_CELLS)
    {
        return None;
    }
    let cell = |place: Option<(usize, usize)>| place.map(|(x, y)| y * columns + x);
    Some((columns, rows, old.into_iter().map(cell).collect()))
}

/// The places of `parts`, where each pair of `uses` is a part and one it
/// uses, by their place in the list. Those in `before` keep theirs where that
/// is good enough.
#[must_use]
pub fn arrange(parts: &[&str], uses: &BTreeSet<(usize, usize)>, before: &Places) -> Places {
    let count = parts.len();
    if count == 0 {
        return Places::new();
    }
    let links = Links::new(count, uses);
    let known = known(parts, before).and_then(|(columns, rows, at)| {
        let grid = Grid::new(columns, rows)?;
        Some((columns, keep(&links, &grid, &at)))
    });
    let (columns, at) = known.unwrap_or_else(|| {
        let columns = count.isqrt();
        let found = Grid::new(columns, count.div_ceil(columns)).and_then(|grid| {
            let tries = (1..=STARTS).map(|start| search(&links, &grid, start));
            tries.min().map(|(_, at)| at)
        });
        (columns, found.unwrap_or_else(|| in_order(&links)))
    });
    let place =
        |(name, cell): (&&str, usize)| ((*name).to_owned(), (cell % columns, cell / columns));
    parts.iter().zip(at).map(place).collect()
}

#[cfg(test)]
#[path = "places_tests.rs"]
mod tests;
