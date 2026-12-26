//! The part of the project map (`repo_map`) that an agent of a team starts
//! with, so it doesn't spend its first turns looking for the code. It is
//! built with no model.

use std::cmp::Reverse;

use crate::cartography::symbol::FileSymbols;
use crate::plan::{Item, Plan, Task};
use crate::surgical::map::{MapOptions, repo_map};

/// Most bytes of the outline. The agent pays for them at every turn.
pub const START_MAP_BYTES: usize = 8 * 1024;

/// What to add to the [`brief`](super::brief()) of `task`: the outline of the
/// code around it, the nearest files first, up to [`START_MAP_BYTES`].
/// `None` when the plan doesn't have the task or no file fits.
#[must_use]
pub fn start_map<'a>(
    plan: &Plan,
    task: &str,
    files: impl IntoIterator<Item = &'a FileSymbols>,
) -> Option<String> {
    let task = plan.tasks.iter().find(|t| t.id == task)?;
    let named = named_paths(plan, task);
    let mut files: Vec<&FileSymbols> = files.into_iter().collect();
    files.sort_by_cached_key(|file| (Reverse(nearness(file.path(), &named)), file.path()));

    let mut left = START_MAP_BYTES;
    let mut near = Vec::new();
    for &file in &files {
        let alone = repo_map([file], options(left));
        if alone.files_omitted == 0 {
            left = left.saturating_sub(alone.text.len());
            near.push(file);
        } else if !named.contains(&file.path()) {
            // Smaller files after it are farther away.
            break;
        }
    }
    if near.is_empty() {
        return None;
    }
    Some(format!(
        "\n\nThe code around your task as you start: {} of the {} Rust files of the project, with \
         the lines of each symbol. Look here before you search. `repo_map` shows the rest.\n{}",
        near.len(),
        files.len(),
        repo_map(near, options(START_MAP_BYTES)).text
    ))
}

fn options(max_bytes: usize) -> MapOptions<'static> {
    MapOptions {
        max_bytes,
        ..MapOptions::default()
    }
}

/// The files the plan names for `task`: those of its code and its contracts.
fn named_paths<'a>(plan: &'a Plan, task: &'a Task) -> Vec<&'a str> {
    let shared = |name: &String| task.provides.contains(name) || task.needs.contains(name);
    let contracts = plan.contracts.iter().filter(|c| shared(&c.name));
    let items = task.owns.iter().chain(contracts.map(|c| &c.item));
    items.map(Item::path).collect()
}

/// How many bytes `path` starts with in common with the nearest of `named`:
/// files of one directory, and of one name there, share the most.
fn nearness(path: &str, named: &[&str]) -> usize {
    let common = |other: &&str| {
        let pairs = path.bytes().zip(other.bytes());
        pairs.take_while(|(a, b)| a == b).count()
    };
    named.iter().map(common).max().unwrap_or(0)
}
