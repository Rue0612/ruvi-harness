//! How long the lines of a project's map take to read, guessed from the
//! places of its cards alone, to pick places by (decision `0055`). Ruvi draws
//! the real lines: this needs no screen size.

use std::cmp::Reverse;
use std::collections::{BTreeSet, BinaryHeap};

use crate::team_places::Slot;

/// Seconds for a line that can't be drawn.
const HIDDEN: f64 = 8.0;
/// Seconds for each corner of a line.
const CORNER: f64 = 1.53;
/// Seconds for a step down or up, and for a step across, which is longer.
const DOWN: f64 = 0.14;
const ACROSS: f64 = 0.25;
/// The same steps as the search counts them, and what it adds for a corner
/// and for crossing the line of another goal.
const STEPS: [u32; 4] = [18, 18, 32, 32];
const TURN: u32 = 10;
const CROSSING: u32 = 60;
/// Lines that fit side by side between two cards.
const SIDE_BY_SIDE: u8 = 2;
/// The grid reaches at least this many rows from the middle.
const ROWS: i16 = 7;
/// Cards are at odd points of the grid and the gaps at even ones: three
/// columns of cards make seven points across.
const WIDTH: usize = 7;

/// A line from a goal to one of its teams. Lines of one goal, which has a
/// number from 1, may share their way.
#[derive(Clone, Copy, Debug)]
pub struct Link {
    pub goal: u16,
    pub from: Slot,
    pub to: Slot,
}

/// The seconds to read every one of `links` between `cards`.
pub fn seconds(cards: &BTreeSet<Slot>, links: &[Link]) -> f64 {
    let mut grid = Grid::new(cards);
    let mut order: Vec<_> = links.iter().collect();
    // The short ones first: they have the fewest ways.
    order.sort_by_key(|link| {
        let (across, down) = apart(link.from, link.to);
        (across * 2 + down, link.goal, link.from, link.to)
    });
    order.into_iter().map(|link| grid.draw(link)).sum()
}

fn apart(a: Slot, b: Slot) -> (u32, u32) {
    (u32::from(a.0.abs_diff(b.0)), u32::from(a.1.abs_diff(b.1)))
}

struct Grid {
    rows: i16,
    height: usize,
    card: Vec<bool>,
    /// The lines on each of the four sides of a point.
    used: Vec<[u8; 4]>,
    /// The goal whose line runs down, and across, a point.
    who: Vec<[u16; 2]>,
}

impl Grid {
    fn new(cards: &BTreeSet<Slot>) -> Self {
        let furthest = cards.iter().map(|card| card.1.saturating_abs()).max();
        let rows = furthest.map_or(ROWS, |row| row.saturating_add(1).max(ROWS));
        let height = 4 * usize::from(rows.unsigned_abs()) + 3;
        let points = WIDTH * height;
        let mut grid = Self {
            rows,
            height,
            card: vec![false; points],
            used: vec![[0; 4]; points],
            who: vec![[0; 2]; points],
        };
        for &card in cards {
            let point = grid.point(card);
            if let Some(there) = grid.card.get_mut(point) {
                *there = true;
            }
        }
        grid
    }

    fn point(&self, (column, row): Slot) -> usize {
        let x = usize::from((2 * column + 3).unsigned_abs());
        let y = usize::from((2 * (row + self.rows) + 1).unsigned_abs());
        y * WIDTH + x
    }

    /// The point one step from `point` towards `way`: up, down, left, right.
    fn step(&self, point: usize, way: usize) -> Option<usize> {
        let (x, y) = (point % WIDTH, point / WIDTH);
        match way {
            0 => (y > 0).then(|| point - WIDTH),
            1 => (y + 1 < self.height).then(|| point + WIDTH),
            2 => (x > 0).then(|| point - 1),
            _ => (x + 1 < WIDTH).then(|| point + 1),
        }
    }

    /// Draws the cheapest way for `link` and says how long it takes to read.
    fn draw(&mut self, link: &Link) -> f64 {
        let (from, to) = (self.point(link.from), self.point(link.to));
        let (across, down) = apart(link.from, link.to);
        let straight = across.saturating_sub(1) * 64 + down.saturating_sub(1) * 36 + 16;
        // A way much longer than the straight one is not looked for.
        let limit = straight * 3 / 2 + 100;
        // A state is a point and the way the line goes there.
        let mut cost = vec![u32::MAX; self.card.len() * 4];
        let mut came = vec![usize::MAX; self.card.len() * 4];
        let mut queue = BinaryHeap::new();
        for way in 0..4 {
            cost[from * 4 + way] = 0;
            queue.push(Reverse((0, from * 4 + way)));
        }
        while let Some(Reverse((so_far, state))) = queue.pop() {
            let (point, way) = (state / 4, state % 4);
            if cost[state] < so_far {
                continue;
            }
            if point == to {
                return self.take(&came, state, from, link.goal);
            }
            if so_far > limit {
                break;
            }
            for next in 0..4 {
                // No way back, and a line leaves its card straight.
                if next ^ 1 == way || (point == from && next != way) {
                    continue;
                }
                let Some(there) = self.step(point, next) else {
                    continue;
                };
                if (there != to && self.card[there]) || self.used[point][next] >= SIDE_BY_SIDE {
                    continue;
                }
                let turned = if next == way { 0 } else { TURN };
                let other = self.who[there][usize::from(next < 2)];
                let crosses = there != to && other != 0 && other != link.goal;
                let total = so_far + STEPS[next] + turned + if crosses { CROSSING } else { 0 };
                let onward = there * 4 + next;
                if total < cost[onward] {
                    cost[onward] = total;
                    came[onward] = state;
                    queue.push(Reverse((total, onward)));
                }
            }
        }
        HIDDEN
    }

    /// Marks the way that ends in `state` as taken by `goal`.
    fn take(&mut self, came: &[usize], mut state: usize, from: usize, goal: u16) -> f64 {
        let mut seconds = 0.0;
        while came[state] != usize::MAX {
            let before = came[state];
            let (point, way, there) = (before / 4, state % 4, state / 4);
            if before % 4 != way && point != from {
                seconds += CORNER;
            }
            seconds += if way < 2 { DOWN } else { ACROSS };
            self.used[point][way] += 1;
            self.used[there][way ^ 1] += 1;
            let along = usize::from(way >= 2);
            if !self.card[there] {
                self.who[there][along] = goal;
            }
            if point != from {
                self.who[point][along] = goal;
            }
            state = before;
        }
        seconds
    }
}

#[cfg(test)]
#[path = "team_lines_tests.rs"]
mod tests;
