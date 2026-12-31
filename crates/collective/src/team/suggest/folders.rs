//! The folders that the parts of one program show in on the code map, before
//! anybody organizes them (harness decision `0115`): the same groups as the
//! areas of a project, of parts instead of files.

use std::collections::{BTreeMap, BTreeSet};

use super::links::{Links, unit_of};
use super::{Evidence, group, names, valid_files};
use crate::cartography::parts::{Part, Parts};

/// The parts in each folder, by its name. A part in none has no folder.
pub type Folders = BTreeMap<String, BTreeSet<String>>;

/// With as many parts as this or fewer, all are on the screen at once, and
/// folders would only hide them.
const FEW_PARTS: usize = 9;
/// The name of a folder whose files share no word, before its number.
const FALLBACK: &str = "group";
/// Fewest parts that make a folder.
const MIN_PARTS: usize = 2;

/// The folders that `evidence` speaks for. A part is in the one with most of
/// its files, or in the one with its own name.
#[must_use]
pub fn suggest_folders(parts: &Parts, evidence: &Evidence<'_>) -> Folders {
    if parts.len() <= FEW_PARTS {
        return Folders::new();
    }
    let own: BTreeSet<&str> = files_of(parts.values()).collect();
    let mut evidence = evidence.clone();
    evidence.files.retain(|file| own.contains(file));
    let (from, to) = (&own, &own);
    evidence
        .uses
        .retain(|(a, b), _| from.contains(a) && to.contains(b));
    let links = Links::new(&valid_files(&evidence), &evidence);
    let mut groups = group::groups(links.modules.len(), &links.weights);
    groups.retain(|modules| modules.len() > 1);
    let names: Vec<String> = names::names(&links.modules, &groups, FALLBACK)
        .iter()
        .map(|name| name.to_lowercase())
        .collect();
    let group_of: BTreeMap<&str, usize> = groups
        .iter()
        .enumerate()
        .flat_map(|(at, modules)| modules.iter().map(move |&module| (module, at)))
        .map(|(module, at)| (links.modules[module].as_str(), at))
        .collect();
    let folder_of = |name: &String, part: &Part| {
        if names.contains(name) {
            return Some(name.clone());
        }
        let modules: BTreeSet<String> = part.files.iter().filter_map(|f| unit_of(f)).collect();
        let mut counts = vec![0_usize; groups.len()];
        for module in &modules {
            if let Some(&at) = group_of.get(module.as_str()) {
                counts[at] += 1;
            }
        }
        let most = most_of(counts.into_iter().enumerate())?;
        Some(names[most].clone())
    };
    let mut folders = Folders::new();
    for (name, part) in parts {
        if let Some(folder) = folder_of(name, part) {
            folders.entry(folder).or_default().insert(name.clone());
        }
    }
    folders.retain(|_, parts| parts.len() >= MIN_PARTS);
    folders
}

/// `before` without the parts that are gone. A new part goes in the folder
/// with most of the parts that it uses or that use it, if there is one.
#[must_use]
pub fn follow_code(before: &Folders, parts: &Parts, known: &BTreeSet<String>) -> Folders {
    let mut folders = before.clone();
    for (name, part) in parts.iter().filter(|(name, _)| !known.contains(*name)) {
        let linked: BTreeSet<&String> = part.needs.iter().chain(&part.users).collect();
        let counts = before
            .iter()
            .map(|(folder, held)| (folder, linked.iter().filter(|p| held.contains(**p)).count()));
        if let Some(folder) = most_of(counts) {
            let held = folders.entry(folder.clone()).or_default();
            held.insert(name.clone());
        }
    }
    for held in folders.values_mut() {
        held.retain(|name| parts.contains_key(name));
    }
    folders.retain(|_, held| !held.is_empty());
    folders
}

/// The one with the highest count, the first of them. None with only zeros.
fn most_of<T>(counts: impl Iterator<Item = (T, usize)>) -> Option<T> {
    let mut best: Option<(T, usize)> = None;
    for (one, count) in counts.filter(|(_, count)| *count > 0) {
        if best.as_ref().is_none_or(|(_, most)| count > *most) {
            best = Some((one, count));
        }
    }
    best.map(|(one, _)| one)
}

fn files_of<'a>(parts: impl Iterator<Item = &'a Part>) -> impl Iterator<Item = &'a str> {
    parts.flat_map(|part| part.files.iter().map(String::as_str))
}

#[cfg(test)]
#[path = "folders_tests.rs"]
mod tests;
