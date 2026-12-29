//! How one reference finds its targets by name, and whether that name proves
//! them (design §4, Graph).

use super::ambient::{Ambient, ambient_with_expanded, join_strs};
use super::graph::{GraphFile, MAX_CANDIDATES, NodeId};
use super::index::{NameIndex, ScopeView};
use super::names::shared_scope;
use super::refs::{RefKind, SymbolRef};
use super::std_names::is_std_method;
use super::symbol::{SymbolKind, SymbolRecord};

/// The resolution of one reference from one symbol.
pub(super) struct Lookup<'s, 'p, 'a> {
    pub(super) names: &'p NameIndex<'a>,
    pub(super) file: u32,
    pub(super) graph_file: &'a GraphFile,
    pub(super) scope: ScopeView<'s, 'p, 'a>,
    pub(super) source: &'a SymbolRecord,
}

impl<'a> Lookup<'_, '_, 'a> {
    pub(super) fn resolve(&self, key: &[&'a str], expanded: &mut Vec<&'a str>) -> Vec<NodeId> {
        if key.is_empty() {
            return Vec::new();
        }
        let local = self.in_file(key);
        if !local.is_empty() {
            return local;
        }
        if let Some(imported) = self.imported(key, expanded) {
            return imported;
        }
        self.across(key)
    }

    /// Whether `targets` may not be what `reference` calls: there are
    /// several, or the name alone can't tell them from a method of the
    /// standard library, as in `items.len()`. A longer path, a `use` of the
    /// name or a function of the same file does tell.
    pub(super) fn is_guess(&self, reference: &SymbolRef, targets: &[NodeId]) -> bool {
        let [target] = targets else {
            return !targets.is_empty();
        };
        let [name] = reference.path.as_slice() else {
            return false;
        };
        reference.kind == RefKind::Calls
            && is_std_method(name)
            && self.scope.named(name).is_none()
            && !self.is_function_beside(*target)
    }

    /// Whether `node` is a function, not a method, of the source's file.
    fn is_function_beside(&self, node: NodeId) -> bool {
        let symbol = self.graph_file.symbols.get(node.symbol as usize);
        node.file == self.file && symbol.is_some_and(|found| found.kind == SymbolKind::Fn)
    }

    /// Same-file candidates sharing the most scope with the source.
    fn in_file(&self, key: &[&str]) -> Vec<NodeId> {
        let mut iter = self.names.matching_in_file(self.file, key);
        let Some(first) = iter.next() else {
            return Vec::new();
        };
        let Some(second) = iter.next() else {
            return if self.graph_file.symbols.get(first.symbol as usize).is_some() {
                vec![first]
            } else {
                Vec::new()
            };
        };
        let mut best: Option<usize> = None;
        let mut nodes = Vec::new();
        let mut overflow = false;
        for node in [first, second].into_iter().chain(iter) {
            let Some(symbol) = self.graph_file.symbols.get(node.symbol as usize) else {
                continue;
            };
            let shared = shared_scope(&symbol.qualname, &self.source.qualname);
            match best {
                None => {
                    best = Some(shared);
                    nodes.push(node);
                }
                Some(current) if shared > current => {
                    best = Some(shared);
                    nodes.clear();
                    nodes.push(node);
                    overflow = false;
                }
                Some(current) if shared == current => {
                    if nodes.len() < MAX_CANDIDATES {
                        nodes.push(node);
                    } else {
                        overflow = true;
                    }
                }
                Some(_) => {}
            }
        }
        if overflow { Vec::new() } else { nodes }
    }

    pub(super) fn ambient(
        &self,
        key: &[&'a str],
        unresolved: bool,
        expanded: &mut Vec<&'a str>,
    ) -> Option<Ambient> {
        let named_path = key.first().and_then(|first| self.scope.named(first));
        ambient_with_expanded(key, named_path, self.scope.globs(), unresolved, expanded)
    }

    /// Candidates through a `use` visible from the source: a named import
    /// whose alias is the key's first segment, else glob imports.
    fn imported(&self, key: &[&'a str], expanded: &mut Vec<&'a str>) -> Option<Vec<NodeId>> {
        if let Some(import_path) = key.first().and_then(|first| self.scope.named(first)) {
            join_strs(import_path, &key[1..], expanded);
            return Some(self.across(expanded));
        }
        if !self.scope.has_globs() {
            return None;
        }
        let mut found = Vec::new();
        for glob_path in self.scope.globs() {
            join_strs(glob_path, key, expanded);
            found.extend(self.across(expanded));
        }
        (!found.is_empty()).then(|| bounded(dedup(found)))
    }

    /// Candidates in the source's crate, else anywhere in the tree.
    fn across(&self, key: &[&str]) -> Vec<NodeId> {
        match collect_bounded(self.names.matching_in_crate(self.file, key)) {
            TierMatch::Bounded(nodes) => nodes,
            TierMatch::TooMany => Vec::new(),
            TierMatch::Empty => match collect_bounded(self.names.matching_global(key)) {
                TierMatch::Bounded(nodes) => nodes,
                TierMatch::Empty | TierMatch::TooMany => Vec::new(),
            },
        }
    }
}

/// Outcome of scanning one tier up to [`MAX_CANDIDATES`] + 1 matches.
enum TierMatch {
    Empty,
    Bounded(Vec<NodeId>),
    TooMany,
}

fn collect_bounded(iter: impl Iterator<Item = NodeId>) -> TierMatch {
    let mut nodes = Vec::new();
    for node in iter {
        if nodes.len() == MAX_CANDIDATES {
            return TierMatch::TooMany;
        }
        nodes.push(node);
    }
    if nodes.is_empty() {
        TierMatch::Empty
    } else {
        TierMatch::Bounded(nodes)
    }
}

/// `nodes`, or none when there are more than [`MAX_CANDIDATES`].
fn bounded(nodes: Vec<NodeId>) -> Vec<NodeId> {
    if nodes.len() > MAX_CANDIDATES {
        Vec::new()
    } else {
        nodes
    }
}

/// `nodes` sorted, without repeats.
fn dedup(mut nodes: Vec<NodeId>) -> Vec<NodeId> {
    nodes.sort_unstable();
    nodes.dedup();
    nodes
}
