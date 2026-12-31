//! Suggests the areas of a project from its code (decision `0037`), with no
//! model: which files use each other, which changed together in the history,
//! and which share a directory or the start of a name.
//!
//! Only a suggestion: the user changes it and says yes. Names and paths come
//! from the repository, so only those that [`Item`] takes are used. The same
//! input always gives the same areas.

pub mod folders;
mod group;
mod links;
mod names;
mod paths;

use std::collections::BTreeMap;

use serde::Serialize;

use self::links::{Links, unit_of};
use super::areas::MAX_AREAS;
use crate::cartography::graph::{EdgeKind, SymbolGraph};
use crate::plan::Item;

/// Fewest modules that make an area.
const MIN_MODULES: usize = 3;

/// The name of an area whose files share no word, before its number.
const FALLBACK: &str = "Team";

/// How many times a file names something of another one, by their paths.
pub type Uses<'a> = BTreeMap<(&'a str, &'a str), u32>;

/// What a suggestion comes from.
#[derive(Clone, Debug, Default)]
pub struct Evidence<'a> {
    /// Every file of the project.
    pub files: Vec<&'a str>,
    /// Which use each other.
    pub uses: Uses<'a>,
    /// The files that each commit of the history changed.
    pub history: &'a [Vec<String>],
}

/// An area the user may take.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SuggestedArea {
    /// A word most of its files share.
    pub name: String,
    /// The files and directories it would look after.
    pub paths: Vec<Item>,
}

/// The areas a project could have, the largest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Suggestion {
    /// The areas.
    pub areas: Vec<SuggestedArea>,
    /// Files that so many commits change that they say nothing about an
    /// area. One may still be in the directory of some.
    pub busy: Vec<Item>,
}

/// The uses between the files of `graph`. A name with several matches says
/// too little, so it does not count.
#[must_use]
pub fn uses_of(graph: &SymbolGraph) -> Uses<'_> {
    let mut uses = Uses::new();
    for edge in graph.edges() {
        if edge.ambiguous || edge.kind == EdgeKind::Contains || edge.from.file == edge.to.file {
            continue;
        }
        if let (Some((from, _)), Some((to, _))) = (graph.symbol(edge.from), graph.symbol(edge.to)) {
            *uses.entry((&from.path, &to.path)).or_default() += 1;
        }
    }
    uses
}

/// The areas that `evidence` speaks for. Only Rust code is grouped; other
/// files go with their directory.
#[must_use]
pub fn suggest(evidence: &Evidence<'_>) -> Suggestion {
    let files = valid_files(evidence);

    let links = Links::new(&files, evidence);
    let groups = largest(group::groups(links.modules.len(), &links.weights));
    let mut area_of = vec![None; links.modules.len()];
    for (area, modules) in groups.iter().enumerate() {
        for &module in modules {
            area_of[module] = Some(area);
        }
    }
    let module_of = |item: &Item| links.modules.binary_search(&unit_of(item.path())?).ok();
    let owned: Vec<(&Item, Option<usize>)> = files
        .iter()
        .map(|item| (item, module_of(item).and_then(|module| area_of[module])))
        .collect();
    let names = names::names(&links.modules, &groups, FALLBACK);
    let paths = paths::paths(&owned, groups.len());
    let areas = names.into_iter().zip(paths);
    let busy = files
        .iter()
        .filter(|item| module_of(item).is_some_and(|module| links.busy.contains(&module)));
    Suggestion {
        areas: areas
            .map(|(name, paths)| SuggestedArea { name, paths })
            .collect(),
        busy: busy.cloned().collect(),
    }
}

/// The files of `evidence` whose paths can be used.
fn valid_files(evidence: &Evidence<'_>) -> Vec<Item> {
    let mut files: Vec<Item> = evidence
        .files
        .iter()
        .filter_map(|path| Item::parse(path).ok())
        .filter(|item| item.symbol().is_none())
        .collect();
    files.sort_unstable();
    files.dedup();
    files
}

/// The groups worth an area, the largest first.
fn largest(mut groups: Vec<Vec<usize>>) -> Vec<Vec<usize>> {
    groups.retain(|modules| modules.len() >= MIN_MODULES);
    groups.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    groups.truncate(MAX_AREAS);
    groups
}

/// A count as a weight.
fn weight(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests;
