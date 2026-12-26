//! A name for each suggested area: the word of its paths that says most
//! about it. The user can change it.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use super::links::{SEPARATOR, WORD_SEPARATOR};
use super::weight;
use crate::team::areas::MAX_NAME_CHARS;

/// Directories that every project has, so they name nothing.
const COMMON_DIRS: [&str; 3] = ["crates", "src", "lib"];
/// The name when no word is left, before its number.
const FALLBACK: &str = "Team";

/// A name for each of `groups` of `modules`, all different.
pub fn names(modules: &[String], groups: &[Vec<usize>]) -> Vec<String> {
    let mut everywhere: BTreeMap<String, usize> = BTreeMap::new();
    let mut inside: Vec<BTreeMap<String, usize>> = Vec::new();
    for group in groups {
        let mut words = BTreeMap::new();
        for word in group.iter().flat_map(|&module| words_of(&modules[module])) {
            *everywhere.entry(word.clone()).or_default() += 1;
            *words.entry(word).or_default() += 1;
        }
        inside.push(words);
    }
    // Best is in all of the area and nowhere else.
    let mut fits = Vec::new();
    for (group, words) in inside.iter().enumerate() {
        // A word of a single module says nothing about the others.
        for (word, &count) in words.iter().filter(|(_, count)| **count > 1) {
            let fit = 2.0 * weight(count) / weight(groups[group].len() + everywhere[word]);
            fits.push((fit, Reverse(word), Reverse(group)));
        }
    }
    fits.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| (&b.1, b.2).cmp(&(&a.1, a.2)))
    });

    let mut names = vec![None; groups.len()];
    let mut taken = BTreeSet::new();
    for (_, Reverse(word), Reverse(group)) in fits {
        if names[group].is_none() && taken.insert(word) {
            names[group] = Some(word.clone());
        }
    }
    names
        .into_iter()
        .enumerate()
        .map(|(at, name)| name.unwrap_or_else(|| format!("{FALLBACK} {}", at + 1)))
        .collect()
}

/// The words of a module's path that could name an area: its directories,
/// its name, and the first word of its name.
fn words_of(module: &str) -> BTreeSet<String> {
    let name = module.rsplit(SEPARATOR).next().unwrap_or(module);
    let first = name.split(WORD_SEPARATOR).next().unwrap_or(name);
    let parts = module.split(SEPARATOR).chain([first]);
    parts
        .filter(|part| !COMMON_DIRS.contains(part))
        .map(title)
        .filter(|title| (1..=MAX_NAME_CHARS).contains(&title.chars().count()))
        .collect()
}

/// `git_reader` as `Git reader`.
fn title(part: &str) -> String {
    let words = part.replace([WORD_SEPARATOR, '-', '.'], " ");
    let words = words.trim();
    let mut chars = words.chars();
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    first.into_iter().chain(chars).collect()
}
