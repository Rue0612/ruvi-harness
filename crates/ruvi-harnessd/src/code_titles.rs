//! What a part's commits say they did, for the code map (decision `0115`).
//!
//! A title is the only sentence about a change that a person approved and
//! that needs no AI to read. One that touched few parts says more about each
//! than one that touched them all, so those come first.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use collective::cartography::parts::Parts;

use crate::backend::permission::cut_chars;
use crate::git_reader::TitledCommit;
use crate::hidden_chars::show_hidden;

/// The most titles of one part.
const MAX_TITLES: usize = 2;
/// The longest title.
const MAX_TITLE_CHARS: usize = 120;
/// Kinds of commit (`docs: …`) after which the code does what it did before.
const SAME_CODE: [&str; 5] = ["docs", "test", "style", "ci", "chore"];

/// What the commits of one part did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Titles {
    /// The ones that say the most about it.
    pub first: Vec<String>,
    /// How many more there are.
    pub more: usize,
}

/// The kind of a commit, when its title starts with one, and what it did.
fn split_kind(title: &str) -> (&str, &str) {
    let Some((kind, did)) = title.split_once(": ") else {
        return ("", title);
    };
    let word = kind.split(['(', '!']).next().unwrap_or(kind);
    let is_kind = !word.is_empty() && word.chars().all(|c| c.is_ascii_lowercase());
    if is_kind { (word, did) } else { ("", title) }
}

/// What a title says, as a sentence; `None` when the code does the same.
fn sentence(title: &str) -> Option<String> {
    let (kind, did) = split_kind(title.trim());
    if SAME_CODE.contains(&kind) {
        return None;
    }
    let mut chars = did.trim().chars();
    let first = chars.next()?.to_uppercase();
    let did: String = first.chain(chars).collect();
    Some(cut_chars(&show_hidden(&did), MAX_TITLE_CHARS))
}

/// The titles of `commits`, newest first, by the program and the name of the
/// parts whose files they changed. Those titled `checkpoint`, the harness's
/// own word for saved work, say nothing.
pub(crate) fn by_part<'a>(
    commits: &[TitledCommit],
    checkpoint: &str,
    programs: &'a BTreeMap<String, Parts>,
) -> HashMap<(&'a str, &'a str), Titles> {
    let mut part_of: HashMap<&str, (&str, &str)> = HashMap::new();
    for (dir, parts) in programs {
        for (name, part) in parts {
            part_of.extend(part.files.iter().map(|f| (f.as_str(), (&**dir, &**name))));
        }
    }
    let mut found: HashMap<_, Vec<(usize, String)>> = HashMap::new();
    for commit in commits.iter().filter(|c| c.title != checkpoint) {
        let Some(did) = sentence(&commit.title) else {
            continue;
        };
        let paths = commit.paths.iter();
        let parts: BTreeSet<_> = paths.filter_map(|p| part_of.get(p.as_str())).collect();
        for &&part in &parts {
            let of_part = found.entry(part).or_default();
            of_part.push((parts.len(), did.clone()));
        }
    }
    let ranked = found.into_iter().map(|(part, mut titles)| {
        titles.sort_by_key(|(parts, _)| *parts);
        let more = titles.len().saturating_sub(MAX_TITLES);
        titles.truncate(MAX_TITLES);
        let first = titles.into_iter().map(|(_, did)| did).collect();
        (part, Titles { first, more })
    });
    ranked.collect()
}

#[cfg(test)]
#[path = "code_titles_tests.rs"]
mod tests;
