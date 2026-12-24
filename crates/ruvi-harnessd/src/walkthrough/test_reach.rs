//! Which changed functions no test was found to reach
//! (`docs/reviewer-design.md` §1), at 0 tokens.
//!
//! The graph resolves calls by name, so an absent path is "not found", never
//! "untested": a test that runs the program as a process, or a function
//! passed as a value, is not seen.

use std::collections::BTreeMap;

use collective::cartography::arch_diff::SymbolKey;
use collective::cartography::graph::{NodeId, SymbolGraph};
use collective::cartography::symbol::SymbolKind;

use super::{Cohort, callers, symbol_cohort};
use crate::proofs::is_test;

/// Added to the body of a function no test reaches.
pub const NO_TEST_FOUND: &str = "No test found that reaches it.";
/// Added to the body of a function reached only through ambiguous names.
pub const UNCERTAIN_TEST: &str = "A test may reach it, but the name is ambiguous.";
/// The function the operating system or cargo starts.
const ENTRY_POINT: &str = "main";
/// Start of a trait impl's qualname (`<Disk as Store>::save`).
const TRAIT_IMPL_PREFIX: char = '<';

/// What the tests of one tree reach.
pub struct TestReach<'a> {
    graph: &'a SymbolGraph,
    reached: BTreeMap<NodeId, bool>,
}

impl<'a> TestReach<'a> {
    /// Follows the calls of every test in `graph`.
    #[must_use]
    pub fn new(graph: &'a SymbolGraph) -> Self {
        let tests: Vec<NodeId> = graph
            .nodes()
            .filter(|node| graph.key(*node).is_some_and(|key| is_test(&key)))
            .collect();
        Self {
            graph,
            reached: graph.called_from(&tests),
        }
    }

    /// The sentence to add to the body of `key` at `node`, or `None` when a
    /// test reaches it or the graph cannot tell.
    #[must_use]
    pub fn note(&self, key: &SymbolKey, node: NodeId) -> Option<&'static str> {
        if !matches!(key.kind, SymbolKind::Fn | SymbolKind::Method)
            || symbol_cohort(&key.path, &key.qualname, key.kind) == Cohort::TestsDocs
            || key.qualname == ENTRY_POINT
        {
            return None;
        }
        match self.reached.get(&node) {
            Some(true) => None,
            Some(false) => Some(UNCERTAIN_TEST),
            // `std` calls many trait methods (`fmt`, `drop`, `from`), and
            // the graph has no edge for it.
            None if key.qualname.starts_with(TRAIT_IMPL_PREFIX)
                && callers(self.graph, node).is_empty() =>
            {
                None
            }
            None => Some(NO_TEST_FOUND),
        }
    }
}
