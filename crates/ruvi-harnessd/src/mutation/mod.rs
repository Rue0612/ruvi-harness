//! Mutation testing on demand (`docs/reviewer-design.md` §3): which changed
//! functions to break, which tests reach each one, and what the runs say.
//!
//! This module decides from data alone. The scratch worktree and Zone C are
//! its caller's, behind [`run::MutationTree`].

mod report;
pub mod run;

pub use self::report::{Answer, FunctionResult, answer};

use std::collections::BTreeSet;

use collective::cartography::arch_diff::{ArchDiff, SymbolKey};
use collective::cartography::graph::{EdgeKind, NodeId, SymbolGraph};
use collective::cartography::symbol::SymbolKind;

use crate::proofs::{PlannedTest, is_test, locate};

/// A changed function and the tests that reach it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The function.
    pub key: SymbolKey,
    /// Every test that may call it, directly or not.
    pub tests: Vec<PlannedTest>,
}

/// The added and changed functions of `diff` that a test of `head` reaches.
/// A function that only moved is left out, as are tests themselves and `main`.
/// A function no test reaches is already a risk of its own, so it isn't
/// here either.
#[must_use]
pub fn plan_mutation(
    diff: &ArchDiff,
    head: &SymbolGraph,
    crate_dirs: &BTreeSet<String>,
) -> Vec<Target> {
    diff.added_symbols
        .iter()
        .chain(&diff.changed_symbols)
        .filter(|key| is_function(key) && !diff.moved_symbols.contains_key(*key))
        .filter_map(|key| {
            let node = head
                .find(&key.path, &key.qualname)
                .into_iter()
                .find(|n| head.symbol(*n).is_some_and(|(_, s)| s.kind == key.kind))?;
            let tests = tests_reaching(head, node, crate_dirs);
            (!tests.is_empty()).then(|| Target {
                key: key.clone(),
                tests,
            })
        })
        .collect()
}

/// Whether `key` is a function a mutation makes sense on.
#[must_use]
pub fn is_function(key: &SymbolKey) -> bool {
    matches!(key.kind, SymbolKind::Fn | SymbolKind::Method)
        && !is_test(key)
        && key.qualname != "main"
}

/// The tests among the callers of `node`, however far.
fn tests_reaching(
    graph: &SymbolGraph,
    node: NodeId,
    crate_dirs: &BTreeSet<String>,
) -> Vec<PlannedTest> {
    let mut seen = BTreeSet::from([node]);
    let mut queue = vec![node];
    while let Some(to) = queue.pop() {
        for edge in graph.edges() {
            if edge.to == to && edge.kind == EdgeKind::Calls && seen.insert(edge.from) {
                queue.push(edge.from);
            }
        }
    }
    seen.into_iter()
        .filter_map(|n| {
            let (file, symbol) = graph.symbol(n)?;
            let key = SymbolKey {
                path: file.path.clone(),
                qualname: symbol.qualname.clone(),
                kind: symbol.kind,
            };
            is_test(&key).then(|| locate(&key, crate_dirs)).flatten()
        })
        .collect()
}

#[cfg(test)]
mod tests;
