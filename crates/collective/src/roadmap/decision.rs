//! The decisions of a project, as a list: a number and a title for each file
//! in [`DECISIONS_DIR`] (decision `0129`).

use super::markdown::{cut, plain};

/// Where a project keeps its decisions, from its top.
pub const DECISIONS_DIR: &str = "docs/decisions";
/// Longest number of a decision.
pub(super) const MAX_NUMBER_DIGITS: usize = 8;
const FILE_SUFFIX: &str = ".md";
/// What may stand before the number in a title.
const TITLE_MARK: &str = "ADR";

/// One decision of a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    /// Its number, as in the name of its file. Two can have the same.
    pub number: String,
    /// What it is about, on one line.
    pub title: String,
}

impl Decision {
    /// The decision in the file called `file`, which begins with `start`. The
    /// title is its first heading, or what the name says when it has none.
    #[must_use]
    pub fn from_file(file: &str, start: &[u8]) -> Option<Self> {
        let (number, name) = parts(file)?;
        // `start` can end in the middle of a character.
        let text = start.utf8_chunks().next().map_or("", |chunk| chunk.valid());
        let heading = text.lines().find_map(|line| line.strip_prefix("# "));
        let title = heading.map(|heading| cut(without_number(&plain(heading), number)));
        let title = title
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| cut(name.replace(['-', '_'], " ").trim()));
        Some(Self {
            number: number.to_owned(),
            title,
        })
    }
}

/// The number of the decision in the file called `file`, such as
/// `0107-a-name.md`, or `None` when that is not the name of one.
#[must_use]
pub fn decision_number(file: &str) -> Option<&str> {
    parts(file).map(|(number, _)| number)
}

/// The first decision that `text` links to, by a path from the project's top.
pub(super) fn first_linked(text: &str) -> Option<&str> {
    text.split("](").skip(1).find_map(|link| {
        let path = link.strip_prefix("./").unwrap_or(link);
        let file = path.strip_prefix(DECISIONS_DIR)?.strip_prefix('/')?;
        decision_number(file.split_once([')', '#'])?.0)
    })
}

pub(super) fn is_number(text: &str) -> bool {
    (1..=MAX_NUMBER_DIGITS).contains(&text.len()) && text.bytes().all(|at| at.is_ascii_digit())
}

/// The number and the name in `file`. A name has only letters, digits, `-`,
/// `_` and `.`, so it can be shown as it is.
fn parts(file: &str) -> Option<(&str, &str)> {
    let (number, name) = file.strip_suffix(FILE_SUFFIX)?.split_once('-')?;
    let plain = |at: char| at.is_alphanumeric() || ['-', '_', '.'].contains(&at);
    let named = name.contains(char::is_alphanumeric) && name.chars().all(plain);
    (is_number(number) && named).then_some((number, name))
}

/// `title` without the `number` it begins with, as in `0107. A title`.
fn without_number<'a>(title: &'a str, number: &str) -> &'a str {
    let unmarked = title.strip_prefix(TITLE_MARK).unwrap_or(title);
    let rest = unmarked.trim_start_matches([' ', '-']).strip_prefix(number);
    let ends = |rest: &&str| !rest.starts_with(char::is_alphanumeric);
    rest.filter(ends).map_or(title, |rest| {
        rest.trim_start_matches(['.', ':', '-', '–', '—', ' '])
    })
}
