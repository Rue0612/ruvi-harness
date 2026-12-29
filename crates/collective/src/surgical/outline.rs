//! `repo_map` when the symbols of every file don't fit its budget: the whole
//! tree with less detail, never its first files in full
//! (`docs/surgical-tools-design.md` §2).
//!
//! It names every file with its count of symbols or, when that is still too
//! much, every directory with its counts. The agent picks where to look from
//! all of the project, instead of paying for a page of files that only come
//! first in the alphabet.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::map::{MAP_INDENT, MAP_KEYWORD, MapOptions};
use super::read::push_display_path;
use crate::cartography::symbol::FileSymbols;

/// What the lines of a list of files are.
const EACH_FILE: &str = "Too many to list: only each file, with its number of symbols.";
/// What the lines of a list of directories are.
const EACH_DIRECTORY: &str = "Too many to list: only each directory, with its files and symbols.";
/// How to see the symbols.
const HOW_TO_SEE_MORE: &str =
    "To see symbols, call repo_map again with the path_prefix of the part you need.";
/// How the directory of files at the top is written.
const TOP: &str = "./";

/// Files and symbols of one directory.
#[derive(Clone, Copy, Default)]
struct Count {
    files: usize,
    symbols: usize,
}

/// Every one of `files` under the prefix of `options`, with as much detail
/// as its budget holds: files, else directories, else the directories above
/// them. `None` when there is nothing to list or not even that fits.
#[must_use]
pub fn repo_outline<'a>(
    files: impl IntoIterator<Item = &'a FileSymbols>,
    options: MapOptions<'_>,
) -> Option<String> {
    let mut selected: Vec<(&str, usize)> = files
        .into_iter()
        .filter(|file| file.path().starts_with(options.path_prefix))
        .map(|file| (file.path(), file.symbols().len()))
        .collect();
    selected.sort_unstable();
    let deepest = selected.iter().map(|(path, _)| depth(path)).max()?;
    let symbols: usize = selected.iter().map(|(_, symbols)| symbols).sum();
    let header = format!(
        "{MAP_KEYWORD} {} files, {symbols} symbols\n",
        selected.len()
    );
    let budget = options.budget();
    let body = std::iter::once_with(|| each_file(&selected))
        .chain(
            (0..=deepest)
                .rev()
                .map(|levels| each_directory(&selected, levels)),
        )
        .find(|body| body.len() <= budget)?;
    Some(format!("{header}{body}{HOW_TO_SEE_MORE}\n"))
}

/// How many directories lead to `path`.
fn depth(path: &str) -> usize {
    path.matches('/').count()
}

/// The first `levels` directories of `path`, with the last slash.
fn directory(path: &str, levels: usize) -> &str {
    path.match_indices('/')
        .take(levels)
        .last()
        .map_or("", |(slash, _)| &path[..=slash])
}

fn push_directory(out: &mut String, directory: &str) {
    push_display_path(out, if directory.is_empty() { TOP } else { directory });
}

/// One line for each file, under its directory.
fn each_file(files: &[(&str, usize)]) -> String {
    let mut by_directory: BTreeMap<&str, Vec<(&str, usize)>> = BTreeMap::new();
    for &(path, symbols) in files {
        let directory = directory(path, depth(path));
        let name = &path[directory.len()..];
        by_directory
            .entry(directory)
            .or_default()
            .push((name, symbols));
    }
    let mut out = format!("{EACH_FILE}\n");
    for (directory, names) in by_directory {
        push_directory(&mut out, directory);
        out.push('\n');
        for (name, symbols) in names {
            out.push_str(MAP_INDENT);
            push_display_path(&mut out, name);
            let _ = writeln!(out, " {symbols}");
        }
    }
    out
}

/// One line for each directory, no deeper than `levels`. What is deeper
/// counts in the one that holds it.
fn each_directory(files: &[(&str, usize)], levels: usize) -> String {
    let mut counts: BTreeMap<&str, Count> = BTreeMap::new();
    for &(path, symbols) in files {
        let count = counts.entry(directory(path, levels)).or_default();
        count.files += 1;
        count.symbols += symbols;
    }
    let mut out = format!("{EACH_DIRECTORY}\n");
    for (directory, Count { files, symbols }) in counts {
        push_directory(&mut out, directory);
        let _ = writeln!(out, " {files} files, {symbols} symbols");
    }
    out
}
