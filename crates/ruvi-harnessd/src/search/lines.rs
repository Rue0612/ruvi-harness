//! The lines that differ between two texts.

/// Most pairs of lines compared. Above it the whole differing part counts as
/// replaced, which only costs tokens.
const MAX_PAIRS: usize = 4_000_000;

/// Which text a line is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    /// Both.
    Same,
    /// The old one alone.
    Old,
    /// The new one alone.
    New,
}

/// A line of either text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Line<'a> {
    pub side: Side,
    pub text: &'a str,
    /// Its number in its own text, from 1: the new one when it is of both.
    pub number: u32,
}

/// Every line of `old` and `new`, in order.
pub(super) fn lines_of<'a>(old: &'a str, new: &'a str) -> Vec<Line<'a>> {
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

/// The places of a longest run of lines in both, in order.
fn common(old: &[&str], new: &[&str]) -> Vec<(usize, usize)> {
    if old.len().saturating_mul(new.len()) > MAX_PAIRS {
        return Vec::new();
    }
    let width = new.len() + 1;
    let mut longest = vec![0_u32; (old.len() + 1) * width];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            longest[i * width + j] = if old[i] == new[j] {
                longest[(i + 1) * width + j + 1] + 1
            } else {
                longest[(i + 1) * width + j].max(longest[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j, mut found) = (0, 0, Vec::new());
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            found.push((i, j));
            (i, j) = (i + 1, j + 1);
        } else if longest[(i + 1) * width + j] >= longest[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    found
}
