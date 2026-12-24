//! Marks as a risk each change that brings in invisible characters
//! (`docs/walkthrough-design.md` §3).

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::review::{HiddenLine, hidden_chars};

use super::{ChangedFile, Item, Status, WalkthroughInput, capitalized, file_item, file_node_id};

/// Lines, and characters, one sentence names before it counts the rest.
const MAX_NAMED: usize = 3;
/// Opens the body of a node that stands for others with such characters.
pub(super) const HAS_HIDDEN: &str = "Has invisible characters. ";

/// Marks the symbols of `items` that hold the characters. A file gets its
/// own node for those in its name or outside its changed symbols.
pub(super) fn mark(input: &WalkthroughInput<'_>, items: &mut Vec<Item>) {
    for file in input.files.iter().filter(|f| f.status != Status::Removed) {
        let in_name = hidden_chars(&file.path);
        if file.hidden.is_empty() && in_name.is_empty() {
            continue;
        }
        let outside = mark_symbols(input, items, file);
        if outside.is_empty() && in_name.is_empty() {
            continue;
        }
        let mut text = String::new();
        if !in_name.is_empty() {
            text += &sentence("in the name", &in_name);
        }
        if !outside.is_empty() {
            text += &on_lines(&outside);
        }
        warn(file_node(input, items, file), &text);
    }
}

/// Marks the changed symbols of `file`; returns the lines in none of them.
fn mark_symbols<'a>(
    input: &WalkthroughInput<'_>,
    items: &mut [Item],
    file: &'a ChangedFile,
) -> Vec<&'a HiddenLine> {
    let mut covered = BTreeSet::new();
    for item in items
        .iter_mut()
        .filter(|item| item.path == file.path && item.status != Status::Removed)
    {
        let Some((_, symbol)) = item.node.and_then(|node| input.head.symbol(node)) else {
            continue;
        };
        let span = symbol.lines.start..=symbol.lines.end;
        let inside: Vec<&HiddenLine> = file
            .hidden
            .iter()
            .filter(|h| span.contains(&h.line))
            .collect();
        if !inside.is_empty() {
            warn(item, &on_lines(&inside));
            covered.extend(inside.iter().map(|h| h.line));
        }
    }
    file.hidden
        .iter()
        .filter(|h| !covered.contains(&h.line))
        .collect()
}

/// The node of `file` itself, added when only its symbols had one.
fn file_node<'a>(
    input: &WalkthroughInput<'_>,
    items: &'a mut Vec<Item>,
    file: &ChangedFile,
) -> &'a mut Item {
    let id = file_node_id(&file.path);
    let at = items
        .iter()
        .position(|item| item.id == id)
        .unwrap_or_else(|| {
            items.push(Item {
                body: format!("{} file.", capitalized(file.status.tag())),
                ..file_item(input, file)
            });
            items.len() - 1
        });
    &mut items[at]
}

/// Puts `text` before the body, where a long body can't push it out.
fn warn(item: &mut Item, text: &str) {
    item.body.insert_str(0, text);
    item.risk = true;
    item.cosmetic = false;
    item.hidden = true;
}

fn on_lines(lines: &[&HiddenLine]) -> String {
    let chars = lines.iter().flat_map(|h| h.chars.iter().copied()).collect();
    let word = if lines.len() == 1 { "line" } else { "lines" };
    let numbers = named(lines.iter().map(|h| h.line.to_string()));
    sentence(&format!("on {word} {numbers}"), &chars)
}

fn sentence(place: &str, chars: &BTreeSet<char>) -> String {
    let codes = named(chars.iter().map(|c| format!("U+{:04X}", u32::from(*c))));
    format!("Invisible characters {place}: {codes}. ")
}

/// `a, b, c and 2 more`.
pub(super) fn named(mut all: impl ExactSizeIterator<Item = String>) -> String {
    let first: Vec<String> = all.by_ref().take(MAX_NAMED).collect();
    let mut text = first.join(", ");
    if all.len() > 0 {
        let _ = write!(text, " and {} more", all.len());
    }
    text
}
