//! How one reference finds its targets by name, and whether that name proves
//! them (design §4, Graph).

use super::ambient::{Ambient, ambient_with_expanded, join_strs};
use super::graph::{GraphFile, MAX_CANDIDATES, NodeId};
use super::index::{NameIndex, ScopeView};
use super::names::shared_scope;
use super::reexports::Reexports;
use super::refs::{RefKind, SymbolRef};
use super::std_names::is_std_method;
use super::symbol::{SymbolKind, SymbolRecord};

/// The resolution of one reference from one symbol.
pub(super) struct Lookup<'s, 'p, 'a> {
    pub(super) names: &'p NameIndex<'a>,
    pub(super) reexports: &'p Reexports<'a>,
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

    /// The type that `key` goes through, as `Disk` in `Disk::new` or in
    /// `Disk::Full`: its variants and derived methods aren't symbols.
    pub(super) fn owner(&self, key: &[&'a str], expanded: &mut Vec<&'a str>) -> Vec<NodeId> {
        let Some((_, owner)) = key.split_last() else {
            return Vec::new();
        };
        let mut found = self.resolve(owner, expanded);
        found.retain(|&node| self.names.is_type(node));
        found
    }

    /// Whether `targets` may not be what `reference` names: there are
    /// several (the `impl` blocks of a type don't count beside it), or the
    /// name alone can't tell them from a method of the standard library, as in `items.len()`. A longer path, a `use` of the
    /// name or a function of the same file does tell.
    pub(super) fn is_guess(&self, reference: &SymbolRef, targets: &[NodeId]) -> bool {
        let target = match targets {
            [] => return false,
            [target] => target,
            _ => return !self.names.is_one_type(targets),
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

    /// Candidates in the source's crate, else anywhere in the tree, else
    /// through the `use` items of the modules that `key` goes through.
    fn across(&self, key: &[&'a str]) -> Vec<NodeId> {
        let found = self.names.across(self.file, key);
        if found.is_empty() {
            return bounded(dedup(self.reexports.follow(self.names, key)));
        }
        found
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
