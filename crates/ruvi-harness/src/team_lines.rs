//! How long the lines of a project's map take to read, guessed from the
//! places of its cards alone, to pick places by (decision `0055`). Ruvi draws
//! the real lines: this needs no screen size.

use std::cmp::Reverse;
#[cfg(test)]
use std::collections::BTreeSet;
use std::collections::BinaryHeap;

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
#[cfg(test)]
pub fn seconds(cards: &BTreeSet<Slot>, links: &[Link]) -> f64 {
    let cards: Vec<Slot> = cards.iter().copied().collect();
    Scorer::default().seconds(&cards, links)
}

fn apart(a: Slot, b: Slot) -> (u32, u32) {
    (u32::from(a.0.abs_diff(b.0)), u32::from(a.1.abs_diff(b.1)))
}

fn min_remaining(point: usize, to: usize) -> u32 {
    let dx = (point % WIDTH).abs_diff(to % WIDTH);
    let dy = (point / WIDTH).abs_diff(to / WIDTH);
    u32::try_from(dx * 32 + dy * 18).unwrap_or(u32::MAX)
}

fn min_link_seconds(link: &Link) -> f64 {
    if link.from == link.to {
        return 0.0;
    }
    let (across, down) = apart(link.from, link.to);
    let steps = f64::from(across * 2) * ACROSS + f64::from(down * 2) * DOWN;
    let corner = if across > 0 && down > 0 { CORNER } else { 0.0 };
    let lower = (steps + corner).min(HIDDEN);
    // A tiny margin keeps floating-point step summation from undercutting this bound.
    (lower - 1e-9).max(0.0)
}

/// Reusable grid and Dijkstra buffers for scoring many candidate layouts.
#[derive(Default)]
pub struct Scorer {
    rows: i16,
    height: usize,
    card: Vec<bool>,
    /// The lines on each of the four sides of a point.
    used: Vec<[u8; 4]>,
    /// The goal whose line runs down, and across, a point.
    who: Vec<[u16; 2]>,
    /// Best search cost per state for the current `generation`.
    cost: Vec<u32>,
    /// Generation stamp marking which entries of `cost` belong to this link.
    stamp: Vec<u32>,
    generation: u32,
    came: Vec<usize>,
    queue: BinaryHeap<Reverse<(u32, usize)>>,
    order: Vec<Link>,
    suffix_min: Vec<f64>,
}

impl Scorer {
    /// The seconds to read every one of `links` between `cards`.
    #[cfg(test)]
    pub fn seconds(&mut self, cards: &[Slot], links: &[Link]) -> f64 {
        self.seconds_within(cards, links, f64::INFINITY)
    }

    /// The seconds to read `links` between `cards`, stopping early once the
    /// partial reading time plus admissible remaining lower bound reaches
    /// `cutoff`.
    pub fn seconds_within(&mut self, cards: &[Slot], links: &[Link], cutoff: f64) -> f64 {
        self.order.clear();
        self.order.extend_from_slice(links);
        // The short ones first: they have the fewest ways.
        self.order.sort_by_key(|link| {
            let (across, down) = apart(link.from, link.to);
            (across * 2 + down, link.goal, link.from, link.to)
        });
        let count = self.order.len();
        self.suffix_min.resize(count + 1, 0.0);
        self.suffix_min[count] = 0.0;
        let mut remaining = 0.0;
        for i in (0..count).rev() {
            remaining += min_link_seconds(&self.order[i]);
            self.suffix_min[i] = remaining;
        }
        if self.suffix_min[0] >= cutoff {
            return self.suffix_min[0];
        }
        self.prepare(cards);
        let mut total = 0.0;
        for i in 0..count {
            if total + self.suffix_min[i] >= cutoff {
                return total + self.suffix_min[i];
            }
            let link = self.order[i];
            total += self.draw(&link);
            if total >= cutoff {
                return total;
            }
        }
        total
    }

    fn prepare(&mut self, cards: &[Slot]) {
        let furthest = cards.iter().map(|card| card.1.saturating_abs()).max();
        let rows = furthest.map_or(ROWS, |row| row.saturating_add(1).max(ROWS));
        let height = 4 * usize::from(rows.unsigned_abs()) + 3;
        let points = WIDTH * height;
        let states = points * 4;
        self.rows = rows;
        self.height = height;
        self.card.resize(points, false);
        self.card.fill(false);
        self.used.resize(points, [0; 4]);
        self.used.fill([0; 4]);
        self.who.resize(points, [0; 2]);
        self.who.fill([0; 2]);
        if self.cost.len() < states {
            self.cost.resize(states, u32::MAX);
            self.stamp.resize(states, 0);
            self.came.resize(states, usize::MAX);
        }
        for &card in cards {
            let point = self.point(card);
            if let Some(there) = self.card.get_mut(point) {
                *there = true;
            }
        }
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

    fn next_generation(&mut self) -> u32 {
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.stamp.fill(0);
            self.generation = 1;
        }
        self.generation
    }

    /// Draws the cheapest way for `link` and says how long it takes to read.
    fn draw(&mut self, link: &Link) -> f64 {
        let (from, to) = (self.point(link.from), self.point(link.to));
        let (across, down) = apart(link.from, link.to);
        let straight = across.saturating_sub(1) * 64 + down.saturating_sub(1) * 36 + 16;
        // A way much longer than the straight one is not looked for.
        let limit = straight * 3 / 2 + 100;
        let generation = self.next_generation();
        self.queue.clear();
        for way in 0..4 {
            let state = from * 4 + way;
            self.stamp[state] = generation;
            self.cost[state] = 0;
            self.came[state] = usize::MAX;
            self.queue.push(Reverse((0, state)));
        }
        while let Some(Reverse((so_far, state))) = self.queue.pop() {
            let (point, way) = (state / 4, state % 4);
            if self.stamp[state] == generation && self.cost[state] < so_far {
                continue;
            }
            if point == to {
                return self.take(state, from, link.goal);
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
                if total.saturating_add(min_remaining(there, to)) > limit {
                    continue;
                }
                let onward = there * 4 + next;
                let best = if self.stamp[onward] == generation {
                    self.cost[onward]
                } else {
                    u32::MAX
                };
                if total < best {
                    self.stamp[onward] = generation;
                    self.cost[onward] = total;
                    self.came[onward] = state;
                    self.queue.push(Reverse((total, onward)));
                }
            }
        }
        HIDDEN
    }

    /// Marks the way that ends in `state` as taken by `goal`.
    fn take(&mut self, mut state: usize, from: usize, goal: u16) -> f64 {
        let mut seconds = 0.0;
        while self.came[state] != usize::MAX {
            let before = self.came[state];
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
