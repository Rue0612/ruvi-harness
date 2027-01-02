//! Grid geometry, neighbor bitmasks, and zero-allocation incremental swap
//! delta scoring for [`super::arrange`].

use std::collections::BTreeSet;

use super::{BESIDE, LONG, MAX_CELLS, UNSEEN, UP, VIEW, signed};

/// Maximum number of linked parts that can fit in a view alongside a part.
pub(super) const MAX_SEEN: usize = VIEW.0 * VIEW.1 - 1;

/// Precomputed `-(seen * UNSEEN / most)` table for `most` and `seen` in
/// `0..=MAX_SEEN`, avoiding integer division in the inner loop.
const UNSEEN_COST: [[i64; MAX_SEEN + 1]; MAX_SEEN + 1] = {
    let mut table = [[0_i64; MAX_SEEN + 1]; MAX_SEEN + 1];
    let mut most = 1;
    while most <= MAX_SEEN {
        let mut seen = 0;
        while seen <= most {
            #[expect(
                clippy::cast_possible_wrap,
                reason = "seen and most are bounded by MAX_SEEN (19)"
            )]
            {
                table[most][seen] = -(seen as i64 * UNSEEN / most as i64);
            }
            seen += 1;
        }
        most += 1;
    }
    table
};

/// Calls `f` with the index of each set bit in `bits`, in ascending order.
pub(super) fn for_each_bit(mut bits: u128, mut f: impl FnMut(usize)) {
    while bits != 0 {
        let n = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        f(n);
    }
}

/// Bit 5 of each of the 10 packed 6-bit counters in a `u64`.
const LANE_HIGH: u64 = {
    let mut mask = 0_u64;
    let mut i = 0;
    while i < 10 {
        mask |= 1_u64 << (i * 6 + 5);
        i += 1;
    }
    mask
};

/// Lane-wise maximum of 10 packed 6-bit counters (`0..=19` per lane).
const fn swar_max_6(a: u64, b: u64) -> u64 {
    let diff = (a | LANE_HIGH) - b;
    let mask = ((diff & LANE_HIGH) >> 5) * 0x1F;
    (a & mask) | (b & !mask)
}

/// Maximum across 20 packed 6-bit counters (`0..=19` per lane) in `counts`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "extracting 60-bit halves and 6-bit lane values"
)]
const fn max_20_lanes(counts: u128) -> usize {
    let lo = (counts as u64) & ((1_u64 << 60) - 1);
    let hi = (counts >> 60) as u64;
    let m = swar_max_6(lo, hi);
    let m = swar_max_6(m & 0x3FFF_FFFF, m >> 30);
    let m = swar_max_6(m & 0x3_FFFF, m >> 18);
    let a = m & 0x3F;
    let b = (m >> 6) & 0x3F;
    let c = (m >> 12) & 0x3F;
    let ab = if a > b { a } else { b };
    (if ab > c { ab } else { c }) as usize
}

/// The parts and who uses whom, by their place in the list.
pub(super) struct Links {
    /// For each part, its links: from, to, and whether it goes both ways.
    pub(super) of: Vec<Vec<(usize, usize, bool)>>,
    /// For each part, a bitmask of those it is linked to (`count <= MAX_CELLS`).
    pub(super) near_mask: Vec<u128>,
    /// For each part, `degree.min(MAX_SEEN)` (`count <= MAX_CELLS`).
    pub(super) most: Vec<usize>,
}

impl Links {
    pub(super) fn new(count: usize, uses: &BTreeSet<(usize, usize)>) -> Self {
        let mut of = vec![Vec::new(); count];
        let mut near_mask = if count <= MAX_CELLS {
            vec![0_u128; count]
        } else {
            Vec::new()
        };
        for &(from, to) in uses.iter().filter(|(from, to)| from != to) {
            let link = (from, to, uses.contains(&(to, from)));
            of[from].push(link);
            of[to].push(link);
            if count <= MAX_CELLS {
                near_mask[from] |= 1_u128 << to;
                near_mask[to] |= 1_u128 << from;
            }
        }
        let most = near_mask
            .iter()
            .map(|mask| (mask.count_ones() as usize).min(MAX_SEEN))
            .collect();
        Self {
            of,
            near_mask,
            most,
        }
    }

    /// Bitmask of all parts whose unseen cost may change when `a` (and
    /// optionally `b`) moves.
    pub(super) fn affected(&self, a: usize, b: Option<usize>) -> u128 {
        let mut mask = (1_u128 << a) | self.near_mask[a];
        if let Some(b) = b {
            mask |= (1_u128 << b) | self.near_mask[b];
        }
        mask
    }

    /// Bitmask of parts adjacent to `a` XOR `b` (their neighbor cell bitmasks
    /// flip `from` and `to` when `a` and `b` swap).
    pub(super) fn xor_near(&self, a: usize, b: Option<usize>) -> u128 {
        self.near_mask[a] ^ b.map_or(0, |b| self.near_mask[b])
    }
}

/// A candidate move of part `a` into cell `to`, swapping with `b` if occupied.
#[derive(Clone, Copy)]
pub(super) struct Swap {
    pub(super) a: usize,
    pub(super) to: usize,
    pub(super) b: Option<usize>,
}

/// Borrowed per-part incremental state used by [`Grid::swap_delta`].
pub(super) struct DeltaState<'a> {
    pub(super) unseen: &'a [i64],
    pub(super) near_cells: &'a [u128; MAX_CELLS],
}

/// Initializes the bitmask of neighbor cells for each part in `at`.
pub(super) fn build_near_cells(links: &Links, at: &[usize]) -> [u128; MAX_CELLS] {
    let mut near_cells = [0_u128; MAX_CELLS];
    for (n, mask) in near_cells.iter_mut().enumerate().take(at.len()) {
        for_each_bit(links.near_mask[n], |other| *mask |= 1_u128 << at[other]);
    }
    near_cells
}

/// The cells of the map.
pub(super) struct Grid {
    columns: usize,
    rows: usize,
    single_view: bool,
    /// `(x, y)` coordinates of each cell index, avoiding division in [`Self::link`].
    coords: [(usize, usize); MAX_CELLS],
    /// Union of all views containing each cell.
    reachable: [u128; MAX_CELLS],
    /// Bitmask of valid 6-bit view counter lanes (`0x3F << (v * 6)`) for each cell.
    valid_views: [u128; MAX_CELLS],
    /// Packed 6-bit lane increments (`1 << (v * 6)`) for relative offset
    /// `(dy + 4) * 7 + (dx + 3)` within a `7 x 9` neighborhood.
    view_inc: [u128; 63],
}

impl Grid {
    /// `None` when it has too many cells.
    pub(super) fn new(columns: usize, rows: usize) -> Option<Self> {
        let cells = columns * rows;
        if cells > MAX_CELLS {
            return None;
        }
        let (wide, tall) = (VIEW.0.min(columns), VIEW.1.min(rows));
        let mut coords = [(0, 0); MAX_CELLS];
        for (cell, slot) in coords.iter_mut().enumerate().take(cells) {
            *slot = (cell % columns, cell / columns);
        }
        let mut view_inc = [0_u128; 63];
        for dy_idx in 0..9_usize {
            for dx_idx in 0..7_usize {
                let mut inc = 0_u128;
                for vy_off in 0..tall {
                    let ry = dy_idx + vy_off;
                    if ry < 4 || ry >= 4 + tall {
                        continue;
                    }
                    for vx_off in 0..wide {
                        let rx = dx_idx + vx_off;
                        if rx >= 3 && rx < 3 + wide {
                            inc |= 1_u128 << ((vy_off * 4 + vx_off) * 6);
                        }
                    }
                }
                view_inc[dy_idx * 7 + dx_idx] = inc;
            }
        }
        let mut reachable = [0_u128; MAX_CELLS];
        let mut valid_views = [0_u128; MAX_CELLS];
        for cell in 0..cells {
            let (cx, cy) = coords[cell];
            let mut vmask = 0_u128;
            let mut union = 0_u128;
            for vy_off in 0..tall {
                if cy < vy_off || cy - vy_off + tall > rows {
                    continue;
                }
                let vy = cy - vy_off;
                for vx_off in 0..wide {
                    if cx < vx_off || cx - vx_off + wide > columns {
                        continue;
                    }
                    let vx = cx - vx_off;
                    vmask |= 0x3F_u128 << ((vy_off * 4 + vx_off) * 6);
                    for y in vy..vy + tall {
                        for x in vx..vx + wide {
                            union |= 1_u128 << (y * columns + x);
                        }
                    }
                }
            }
            valid_views[cell] = vmask;
            reachable[cell] = union;
        }
        Some(Self {
            columns,
            rows,
            single_view: columns <= VIEW.0 && rows <= VIEW.1,
            coords,
            reachable,
            valid_views,
            view_inc,
        })
    }

    pub(super) fn cells(&self) -> usize {
        self.columns * self.rows
    }

    /// Unseen cost for a part at `cell` with `most = degree.min(MAX_SEEN)`
    /// linked parts currently occupying the cells in `bits`.
    pub(super) fn unseen_bits(&self, cell: usize, bits: u128, most: usize) -> i64 {
        let in_reach = bits & self.reachable[cell];
        if in_reach == 0 {
            return 0;
        }
        if in_reach.is_power_of_two() {
            return UNSEEN_COST[most][1];
        }
        let (cx, cy) = self.coords[cell];
        let mut counts = 0_u128;
        for_each_bit(in_reach, |other| {
            let (ox, oy) = self.coords[other];
            counts += self.view_inc[(oy + 4 - cy) * 7 + (ox + 3 - cx)];
        });
        let seen = max_20_lanes(counts & self.valid_views[cell]);
        UNSEEN_COST[most][seen]
    }

    /// What it costs that the best view of part `n` leaves some of those it
    /// is linked to out. `at` has the cell of each part.
    pub(super) fn unseen(&self, links: &Links, at: &[usize], n: usize) -> i64 {
        let most = links.most[n];
        if most == 0 {
            return 0;
        }
        let mut bits = 0_u128;
        for_each_bit(links.near_mask[n], |other| bits |= 1_u128 << at[other]);
        self.unseen_bits(at[n], bits, most)
    }

    pub(super) fn link(&self, at: &[usize], (from, to, both): (usize, usize, bool)) -> i64 {
        Self::link_coords(self.coords[at[from]], self.coords[at[to]], both)
    }

    fn link_coords(from: (usize, usize), to: (usize, usize), both: bool) -> i64 {
        let far = signed(from.0.abs_diff(to.0) + from.1.abs_diff(to.1)) * LONG;
        far + Self::vertical(from.1, to.1, both)
    }

    fn vertical(from_y: usize, to_y: usize, both: bool) -> i64 {
        match from_y.cmp(&to_y) {
            _ if both => 0,
            std::cmp::Ordering::Less => 0,
            std::cmp::Ordering::Equal => BESIDE,
            std::cmp::Ordering::Greater => UP,
        }
    }

    /// Change in link cost from moving `a` from `from` to `to` (swapping with
    /// `b` if present), computed in a single pass without mutating `at`.
    fn links_delta(&self, links: &Links, at: &[usize], from: usize, swap: Swap) -> i64 {
        let c_from = self.coords[from];
        let c_to = self.coords[swap.to];
        let mut delta = 0_i64;
        for &(u, v, both) in &links.of[swap.a] {
            if u == swap.a {
                if Some(v) == swap.b {
                    delta += Self::vertical(c_to.1, c_from.1, both)
                        - Self::vertical(c_from.1, c_to.1, both);
                } else {
                    let c_v = self.coords[at[v]];
                    delta +=
                        Self::link_coords(c_to, c_v, both) - Self::link_coords(c_from, c_v, both);
                }
            } else if Some(u) == swap.b {
                delta +=
                    Self::vertical(c_from.1, c_to.1, both) - Self::vertical(c_to.1, c_from.1, both);
            } else {
                let c_u = self.coords[at[u]];
                delta += Self::link_coords(c_u, c_to, both) - Self::link_coords(c_u, c_from, both);
            }
        }
        if let Some(b) = swap.b {
            for &(u, v, both) in &links.of[b] {
                if u == b && v != swap.a {
                    let c_v = self.coords[at[v]];
                    delta +=
                        Self::link_coords(c_from, c_v, both) - Self::link_coords(c_to, c_v, both);
                } else if v == b && u != swap.a {
                    let c_u = self.coords[at[u]];
                    delta +=
                        Self::link_coords(c_u, c_from, both) - Self::link_coords(c_u, c_to, both);
                }
            }
        }
        delta
    }

    /// Change in total cost from applying `swap`, using `state` for pre-swap
    /// per-part unseen costs and neighbor cell bitmasks. Returns
    /// `(cost_delta, changed_mask)`, where `changed_mask` marks parts written
    /// to `next_unseen`.
    pub(super) fn swap_delta(
        &self,
        links: &Links,
        at: &[usize],
        state: &DeltaState<'_>,
        swap: Swap,
        mut next_unseen: Option<&mut [i64; MAX_CELLS]>,
    ) -> (i64, u128) {
        let from = at[swap.a];
        let mut change = self.links_delta(links, at, from, swap);
        if self.single_view {
            return (change, 0);
        }

        let moved_bits = (1_u128 << from) | (1_u128 << swap.to);
        let ab_flip = if swap
            .b
            .is_some_and(|b| (links.near_mask[swap.a] >> b) & 1 != 0)
        {
            moved_bits
        } else {
            0
        };
        let mut changed_mask = 0_u128;
        let mut record = |n: usize, cell: usize, bits: u128| {
            let cost = self.unseen_bits(cell, bits, links.most[n]);
            change += cost - state.unseen[n];
            changed_mask |= 1_u128 << n;
            if let Some(next) = next_unseen.as_deref_mut() {
                next[n] = cost;
            }
        };

        record(swap.a, swap.to, state.near_cells[swap.a] ^ ab_flip);
        let mut others = links.xor_near(swap.a, swap.b) & !(1_u128 << swap.a);
        if let Some(b) = swap.b {
            others &= !(1_u128 << b);
            record(b, from, state.near_cells[b] ^ ab_flip);
        }
        for_each_bit(others, |n| {
            let cell = at[n];
            if self.reachable[cell] & moved_bits != 0 {
                record(n, cell, state.near_cells[n] ^ moved_bits);
            }
        });
        (change, changed_mask)
    }

    /// What all of it costs.
    pub(super) fn cost(&self, links: &Links, at: &[usize]) -> i64 {
        let of_part = |n: usize| {
            // Each link is in the lists of both its parts.
            let mine = links.of[n].iter().filter(|(from, ..)| *from == n);
            let mine: i64 = mine.map(|link| self.link(at, *link)).sum();
            mine + self.unseen(links, at, n)
        };
        (0..at.len()).map(of_part).sum()
    }
}
