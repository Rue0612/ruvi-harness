//! How a file that a command names changed, for the user to read before a yes
//! (decision `0112`).
//!
//! The agent may have written the file. So nothing of a change is ever left
//! out without a word: one that is too long is not shown at all, and then it
//! can't be allowed.

use serde::{Deserialize, Serialize};

use super::files::Named;

/// Lines that stay the same, shown around each change.
const CONTEXT: usize = 3;
/// The most to show of all files of a command. Ruvi's windows take 10,000
/// lines.
const MAX_LINES: usize = 5_000;
/// The same, in bytes. A character may be shown as six.
const MAX_BYTES: usize = 512 * 1024;
/// The most pairs of lines to compare. Above it the old lines are shown as
/// gone and the new ones as added, which is as true.
const MAX_PAIRS: usize = 4_000_000;

/// The changes are more than anyone would read.
#[derive(Debug, thiserror::Error)]
#[error("its files changed too much to show here, so it can't be allowed")]
pub struct TooMuch;

/// What stands at a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// Nothing.
    Missing,
    /// A directory.
    Directory,
    /// A file with a text.
    File,
    /// What no command may name, or can't be read.
    Other,
}

/// One line of a change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Line {
    /// In both.
    Same(String),
    /// Only in the new one.
    Added(String),
    /// Only in the old one.
    Removed(String),
    /// So many that are in both.
    Skipped(usize),
}

/// How one path changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    /// The path in the project.
    pub path: String,
    /// What it was.
    pub was: Kind,
    /// What it is now.
    pub now: Kind,
    /// The text, when one of them is a file.
    pub lines: Vec<Line>,
}

fn kind(named: Option<&Named>) -> Kind {
    match named {
        None => Kind::Other,
        Some(Named::Missing) => Kind::Missing,
        Some(Named::Directory) => Kind::Directory,
        Some(Named::File(_)) => Kind::File,
    }
}

/// The lines of a file. A line break at the end is an empty last line, so a
/// change of only that shows too.
fn lines(named: Option<&Named>) -> Vec<&str> {
    match named {
        Some(Named::File(text)) => text.split('\n').collect(),
        _ => Vec::new(),
    }
}

/// How `path` went from `was`, `None` when it can't be read, to `now`.
#[must_use]
pub fn between(path: &str, was: Option<&Named>, now: &Named) -> Change {
    Change {
        path: path.to_owned(),
        was: kind(was),
        now: kind(Some(now)),
        lines: around(compare(&lines(was), &lines(Some(now)))),
    }
}

/// Whether all of `changes` can be shown.
#[must_use]
pub fn fits(changes: &[Change]) -> bool {
    let lines = || changes.iter().flat_map(|change| &change.lines);
    let bytes = lines().map(|line| match line {
        Line::Same(text) | Line::Added(text) | Line::Removed(text) => text.len(),
        Line::Skipped(_) => 0,
    });
    lines().count() <= MAX_LINES && bytes.sum::<usize>() <= MAX_BYTES
}

/// Every line of `old` and `new`, in order.
fn compare(old: &[&str], new: &[&str]) -> Vec<Line> {
    let same = |(a, b): &(&&str, &&str)| a == b;
    let start = old.iter().zip(new).take_while(same).count();
    let (old_rest, new_rest) = (&old[start..], &new[start..]);
    let pairs = old_rest.iter().rev().zip(new_rest.iter().rev());
    let end = pairs.take_while(same).count();
    let (old_mid, old_end) = old_rest.split_at(old_rest.len() - end);
    let new_mid = &new_rest[..new_rest.len() - end];
    let keep = |line: &&str| Line::Same((*line).to_owned());
    let mut all: Vec<Line> = old[..start].iter().map(keep).collect();
    middle(old_mid, new_mid, &mut all);
    all.extend(old_end.iter().map(keep));
    all
}

/// Adds the lines of `old` and `new`, with the longest common part kept.
fn middle(old: &[&str], new: &[&str], all: &mut Vec<Line>) {
    let row = new.len() + 1;
    let (mut a, mut b) = (0, 0);
    if old.len().saturating_mul(new.len()) <= MAX_PAIRS {
        // How many lines `old[a..]` and `new[b..]` have in common.
        let mut common = vec![0_u32; (old.len() + 1) * row];
        for a in (0..old.len()).rev() {
            for b in (0..new.len()).rev() {
                common[a * row + b] = if old[a] == new[b] {
                    common[(a + 1) * row + b + 1] + 1
                } else {
                    common[(a + 1) * row + b].max(common[a * row + b + 1])
                };
            }
        }
        while a < old.len() && b < new.len() {
            if old[a] == new[b] {
                all.push(Line::Same(old[a].to_owned()));
                (a, b) = (a + 1, b + 1);
            } else if common[(a + 1) * row + b] >= common[a * row + b + 1] {
                all.push(Line::Removed(old[a].to_owned()));
                a += 1;
            } else {
                all.push(Line::Added(new[b].to_owned()));
                b += 1;
            }
        }
    }
    let gone = old[a..]
        .iter()
        .map(|line| Line::Removed((*line).to_owned()));
    all.extend(gone);
    all.extend(new[b..].iter().map(|line| Line::Added((*line).to_owned())));
}

/// `all` with only [`CONTEXT`] equal lines around each change, and how many
/// others there are.
fn around(all: Vec<Line>) -> Vec<Line> {
    let same = |line: &Line| matches!(line, Line::Same(_));
    let mut near = vec![false; all.len()];
    for at in (0..all.len()).filter(|at| !same(&all[*at])) {
        let end = (at + CONTEXT + 1).min(all.len());
        near[at.saturating_sub(CONTEXT)..end].fill(true);
    }
    let mut shown = Vec::new();
    for (line, near) in all.into_iter().zip(near) {
        match (near, shown.last_mut()) {
            (true, _) => shown.push(line),
            (false, Some(Line::Skipped(count))) => *count += 1,
            (false, _) => shown.push(Line::Skipped(1)),
        }
    }
    shown
}

#[cfg(test)]
#[path = "change_tests.rs"]
mod tests;
