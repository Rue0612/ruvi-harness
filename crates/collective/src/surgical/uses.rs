//! `find_uses`: the symbols that use one symbol, and the ones that use
//! those (`docs/surgical-tools-design.md` §8).
//!
//! The answer is short on purpose: where each user is, never its text. Files
//! come sorted by path and symbols by line, so the same graph always renders
//! the same bytes. A link the graph only guesses is marked, never dropped.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::map::MAP_INDENT;
use super::read::push_display_path;
use crate::cartography::blast::DEFAULT_BLAST_DEPTH;
use crate::cartography::graph::{NodeId, SymbolGraph};
use crate::cartography::symbol::SymbolKind;

/// Keyword that starts the answer's first line.
pub const USES_KEYWORD: &str = "USES";
/// Steps followed when the agent names no depth: only direct users.
pub const DEFAULT_USES_DEPTH: u32 = 1;
/// Most steps the agent may ask for, as many as a review follows.
pub const MAX_USES_DEPTH: u32 = DEFAULT_BLAST_DEPTH;
/// Ends the line of a user that the graph only guesses.
pub const UNSURE_MARK: &str = " ?";

/// Whose users to find.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsesQuery<'a> {
    /// Repository path of the file that has the symbol.
    pub path: &'a str,
    /// Its full name inside the file.
    pub qualname: &'a str,
    /// Its kind; without one, every symbol of that name counts, such as a
    /// type and its `impl` blocks.
    pub kind: Option<SymbolKind>,
    /// Steps to follow, capped at [`MAX_USES_DEPTH`].
    pub depth: u32,
}

/// The users of what `query` names, or `None` when the graph has no such
/// symbol.
#[must_use]
pub fn find_uses(graph: &SymbolGraph, query: UsesQuery<'_>) -> Option<String> {
    let mut found = graph.find(query.path, query.qualname);
    found.retain(|&node| {
        let symbol = graph.symbol(node);
        symbol.is_some_and(|(_, symbol)| query.kind.is_none_or(|kind| symbol.kind == kind))
    });
    if found.is_empty() {
        return None;
    }
    let radius = graph.blast_radius(&found, query.depth.min(MAX_USES_DEPTH));
    let mut by_step: BTreeMap<u32, Vec<NodeId>> = BTreeMap::new();
    for (&node, &hops) in &radius.affected {
        by_step.entry(hops).or_default().push(node);
    }
    let mut text = format!("{USES_KEYWORD} {} in ", query.qualname);
    push_display_path(&mut text, query.path);
    if radius.affected.is_empty() {
        text.push_str(
            ": none found by name. That proves nothing: macros and trait objects hide \
             uses. Check with search_text.\n",
        );
        return Some(text);
    }
    let _ = writeln!(
        text,
        ": {} found, {} not sure",
        radius.affected.len(),
        radius.uncertain.len()
    );
    for (step, nodes) in by_step {
        if step > 1 {
            let _ = writeln!(text, "{step} steps away:");
        }
        push_step(&mut text, graph, nodes, |node| {
            radius.uncertain.contains(&node)
        });
    }
    Some(text)
}

/// Appends one line per file, then one per user in it.
fn push_step(
    text: &mut String,
    graph: &SymbolGraph,
    nodes: Vec<NodeId>,
    unsure: impl Fn(NodeId) -> bool,
) {
    let mut users: Vec<_> = nodes
        .into_iter()
        .filter_map(|node| {
            graph
                .symbol(node)
                .map(|(file, symbol)| (file, symbol, node))
        })
        .collect();
    users.sort_by_key(|(file, symbol, node)| (&file.path, symbol.lines.start, *node));
    let mut path = None;
    for (file, symbol, node) in users {
        if path != Some(&file.path) {
            push_display_path(text, &file.path);
            text.push('\n');
            path = Some(&file.path);
        }
        let _ = writeln!(
            text,
            "{MAP_INDENT}{} {} L{}-{}{}",
            symbol.kind,
            symbol.qualname,
            symbol.lines.start,
            symbol.lines.end,
            if unsure(node) { UNSURE_MARK } else { "" }
        );
    }
}
