//! The lines that differ between two texts.

/// Most half-edit steps explored before falling back to replacing a subrange.
/// Covers exact shortest edit scripts up to 8,192 changed lines while bounding
/// worst-case runtime on completely rewritten huge files.
const MAX_EDIT_STEPS: usize = 4_096;
/// Sentinel indicating a diagonal has no valid path within the edit grid.
const UNREACHABLE: usize = usize::MAX;

/// Which text a line is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Both.
    Same,
    /// The old one alone.
    Old,
    /// The new one alone.
    New,
}

/// A line of either text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line<'a> {
    /// Which text the line belongs to.
    pub side: Side,
    /// The line text without its trailing newline.
    pub text: &'a str,
    /// Its number in its own text, from 1: the new one when it is of both.
    pub number: u32,
}

/// Every line of `old` and `new`, in order.
#[must_use]
pub fn lines_of<'a>(old: &'a str, new: &'a str) -> Vec<Line<'a>> {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let before = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let (old_rest, new_rest) = (&old[before..], &new[before..]);
    let pairs = old_rest.iter().rev().zip(new_rest.iter().rev());
    let after = pairs.take_while(|(a, b)| a == b).count();
    let old_mid = &old_rest[..old_rest.len() - after];
    let new_mid = &new_rest[..new_rest.len() - after];

    let line = |side, text, at: usize| Line {
        side,
        text,
        number: u32::try_from(at + 1).unwrap_or(u32::MAX),
    };
    let mut lines: Vec<Line<'a>> = Vec::with_capacity(new.len() + old_mid.len());
    lines.extend((0..before).map(|at| line(Side::Same, new[at], at)));
    let (mut i, mut j) = (0, 0);
    for (a, b) in common(old_mid, new_mid)
        .into_iter()
        .chain([(old_mid.len(), new_mid.len())])
    {
        lines.extend((i..a).map(|at| line(Side::Old, old_mid[at], before + at)));
        lines.extend((j..b).map(|at| line(Side::New, new_mid[at], before + at)));
        if let Some(text) = new_mid.get(b) {
            lines.push(line(Side::Same, text, before + b));
        }
        (i, j) = (a + 1, b + 1);
    }
    let tail = new.len() - after;
    lines.extend((tail..new.len()).map(|at| line(Side::Same, new[at], at)));
    lines
}

/// A matching diagonal run inside local slices `a[0..n]` and `b[0..m]`.
#[derive(Clone, Copy)]
struct Snake {
    x_start: usize,
    y_start: usize,
    x_end: usize,
    y_end: usize,
}

/// Reusable linear-space frontier buffers for Myers divide-and-conquer.
struct MyersScratch {
    vf: Vec<usize>,
    vb: Vec<usize>,
}

impl MyersScratch {
    fn new(max_d: usize) -> Self {
        let len = 2 * max_d.min(MAX_EDIT_STEPS) + 3;
        Self {
            vf: vec![UNREACHABLE; len],
            vb: vec![UNREACHABLE; len],
        }
    }
}

/// The places of a longest run of lines in both, in order.
fn common(old: &[&str], new: &[&str]) -> Vec<(usize, usize)> {
    if old.is_empty() || new.is_empty() {
        return Vec::new();
    }
    let max_d = (old.len() + new.len()).div_ceil(2);
    let mut scratch = MyersScratch::new(max_d);
    let mut found = Vec::new();
    diff_range(
        old,
        new,
        (0, old.len()),
        (0, new.len()),
        &mut scratch,
        &mut found,
    );
    found
}

/// Appends matching `(old_idx, new_idx)` pairs within `old[a0..a1]` and `new[b0..b1]`.
fn diff_range(
    old: &[&str],
    new: &[&str],
    (mut a0, mut a1): (usize, usize),
    (mut b0, mut b1): (usize, usize),
    scratch: &mut MyersScratch,
    found: &mut Vec<(usize, usize)>,
) {
    while a0 < a1 && b0 < b1 && old[a0] == new[b0] {
        found.push((a0, b0));
        a0 += 1;
        b0 += 1;
    }
    let mut suffix = 0;
    while a0 < a1 && b0 < b1 && old[a1 - 1] == new[b1 - 1] {
        a1 -= 1;
        b1 -= 1;
        suffix += 1;
    }
    if a0 < a1
        && b0 < b1
        && let Some(snake) = find_middle_snake(&old[a0..a1], &new[b0..b1], scratch)
    {
        diff_range(
            old,
            new,
            (a0, a0 + snake.x_start),
            (b0, b0 + snake.y_start),
            scratch,
            found,
        );
        for step in 0..(snake.x_end - snake.x_start) {
            found.push((a0 + snake.x_start + step, b0 + snake.y_start + step));
        }
        diff_range(
            old,
            new,
            (a0 + snake.x_end, a1),
            (b0 + snake.y_end, b1),
            scratch,
            found,
        );
    }
    for step in 0..suffix {
        found.push((a1 + step, b1 + step));
    }
}

/// Finds a middle snake of a shortest edit script between `a` and `b`, or
/// `None` if the edit distance exceeds `2 * MAX_EDIT_STEPS`.
fn find_middle_snake(a: &[&str], b: &[&str], scratch: &mut MyersScratch) -> Option<Snake> {
    let (n, m) = (a.len(), b.len());
    let delta = isize::try_from(n).ok()? - isize::try_from(m).ok()?;
    let limit = (n + m).div_ceil(2).min(MAX_EDIT_STEPS);
    let offset = limit + 1;
    scratch.vf[offset] = 0;
    scratch.vb[offset] = n;

    let limit_signed = isize::try_from(limit).ok()?;
    for d in 1..=limit_signed {
        if let Some(snake) = forward_step(a, b, d, delta, offset, scratch) {
            return Some(snake);
        }
        if let Some(snake) = backward_step(a, b, d, delta, offset, scratch) {
            return Some(snake);
        }
    }
    None
}

fn forward_step(
    old: &[&str],
    new: &[&str],
    depth: isize,
    delta: isize,
    offset: usize,
    scratch: &mut MyersScratch,
) -> Option<Snake> {
    let (old_len, new_len) = (old.len(), new.len());
    let odd = (delta & 1) != 0;
    let mut diag = -depth;
    while diag <= depth {
        let down = if diag < depth {
            let candidate = scratch.vf[offset.wrapping_add_signed(diag + 1)];
            (candidate != UNREACHABLE
                && candidate
                    .checked_add_signed(-diag)
                    .is_some_and(|row| row <= new_len))
            .then_some(candidate)
        } else {
            None
        };
        let right = if diag > -depth {
            let candidate = scratch.vf[offset.wrapping_add_signed(diag - 1)];
            (candidate != UNREACHABLE && candidate < old_len).then_some(candidate + 1)
        } else {
            None
        };
        let Some(x_start) = down.into_iter().chain(right).max() else {
            scratch.vf[offset.wrapping_add_signed(diag)] = UNREACHABLE;
            diag += 2;
            continue;
        };
        let Some(y_start) = x_start.checked_add_signed(-diag) else {
            scratch.vf[offset.wrapping_add_signed(diag)] = UNREACHABLE;
            diag += 2;
            continue;
        };
        let (mut col, mut row) = (x_start, y_start);
        while col < old_len && row < new_len && old[col] == new[row] {
            col += 1;
            row += 1;
        }
        scratch.vf[offset.wrapping_add_signed(diag)] = col;
        if odd {
            let rev_diag = delta - diag;
            if rev_diag > -depth && rev_diag < depth {
                let back_col = scratch.vb[offset.wrapping_add_signed(rev_diag)];
                if back_col != UNREACHABLE && col >= back_col {
                    return Some(Snake {
                        x_start,
                        y_start,
                        x_end: col,
                        y_end: row,
                    });
                }
            }
        }
        diag += 2;
    }
    None
}

fn backward_step(
    old: &[&str],
    new: &[&str],
    depth: isize,
    delta: isize,
    offset: usize,
    scratch: &mut MyersScratch,
) -> Option<Snake> {
    let even = (delta & 1) == 0;
    let mut rev_diag = -depth;
    while rev_diag <= depth {
        let diag = delta - rev_diag;
        let up = if rev_diag < depth {
            let candidate = scratch.vb[offset.wrapping_add_signed(rev_diag + 1)];
            (candidate != UNREACHABLE && candidate.checked_add_signed(-diag).is_some())
                .then_some(candidate)
        } else {
            None
        };
        let left = if rev_diag > -depth {
            let candidate = scratch.vb[offset.wrapping_add_signed(rev_diag - 1)];
            (candidate != UNREACHABLE && candidate > 0).then_some(candidate - 1)
        } else {
            None
        };
        let Some(x_start) = up.into_iter().chain(left).min() else {
            scratch.vb[offset.wrapping_add_signed(rev_diag)] = UNREACHABLE;
            rev_diag += 2;
            continue;
        };
        let Some(y_start) = x_start.checked_add_signed(-diag) else {
            scratch.vb[offset.wrapping_add_signed(rev_diag)] = UNREACHABLE;
            rev_diag += 2;
            continue;
        };
        let (mut col, mut row) = (x_start, y_start);
        while col > 0 && row > 0 && old[col - 1] == new[row - 1] {
            col -= 1;
            row -= 1;
        }
        scratch.vb[offset.wrapping_add_signed(rev_diag)] = col;
        if even && diag >= -depth && diag <= depth {
            let fwd_col = scratch.vf[offset.wrapping_add_signed(diag)];
            if fwd_col != UNREACHABLE && fwd_col >= col {
                return Some(Snake {
                    x_start: col,
                    y_start: row,
                    x_end: x_start,
                    y_end: y_start,
                });
            }
        }
        rev_diag += 2;
    }
    None
}
