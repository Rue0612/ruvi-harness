//! How one reference finds its targets by name, and whether that name proves
//! them (design §4, Graph).

use super::ambient::{Ambient, ambient_with_expanded, join_strs};
use super::graph::{GraphFile, MAX_CANDIDATES, NodeId};
use super::index::{ExpandedImports, ImportScopes, NameIndex, ScopeView, Sort};
use super::names::{path_key_into, shared_scope};
use super::owners::Named;
use super::reexports::Reexports;
use super::refs::{FileRefs, RefKind, SymbolRef};
use super::std_names::is_std_method;
use super::std_types;
use super::symbol::{SymbolKind, SymbolRecord};

/// The names of a whole tree.
#[derive(Clone, Copy)]
pub(super) struct Tree<'p, 'a> {
    pub(super) names: &'p NameIndex<'a>,
    pub(super) reexports: &'p Reexports<'a>,
}

/// A file, with what its `use` items bring in.
pub(super) struct FileUses<'a> {
    file: &'a GraphFile,
    scopes: ImportScopes<'a>,
    paths: ExpandedImports<'a>,
}

impl<'a> FileUses<'a> {
    pub(super) fn new(file: &'a GraphFile, refs: &'a FileRefs) -> Self {
        Self {
            file,
            scopes: ImportScopes::new(&refs.imports),
            paths: ExpandedImports::new(&refs.imports, file.place()),
        }
    }

    /// The names as symbol `from` of this file, number `at`, sees them.
    pub(super) fn lookup<'s, 'p: 's>(
        &'s mut self,
        tree: Tree<'p, 'a>,
        at: u32,
        from: u32,
    ) -> Option<Lookup<'s, 's, 'a>> {
        let source = self.file.symbols.get(from as usize)?;
        Some(Lookup {
            names: tree.names,
            reexports: tree.reexports,
            file: at,
            graph_file: self.file,
            scope: self.scopes.view_for(&source.qualname, &self.paths),
            source,
        })
    }
}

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
    pub(super) fn resolve(
        &self,
        key: &[&'a str],
        sort: Sort,
        expanded: &mut Vec<&'a str>,
    ) -> Vec<NodeId> {
        if key.is_empty() {
            return Vec::new();
        }
        let local = self.in_file(key, sort);
        if !local.is_empty() {
            return local;
        }
        // A `use` brings no method in by its name.
        if sort != Sort::Method
            && let Some(imported) = self.imported(key, sort, expanded)
        {
            return imported;
        }
        self.across(key, sort)
    }

    /// The type or trait that `path` names, when it is one only.
    pub(super) fn type_named(&self, path: &'a [String]) -> Named<'a> {
        let mut key = Vec::new();
        path_key_into(path, self.own_crate(), &mut key);
        let mut expanded = Vec::new();
        match self.resolve(&key, Sort::Type, &mut expanded).as_slice() {
            [one] => Named::Own(*one),
            [] => self.type_outside(&key),
            _ => Named::Unknown,
        }
    }

    /// What `key` names outside the tree, when no type of the tree is it.
    fn type_outside(&self, key: &[&'a str]) -> Named<'a> {
        let (Some(first), Some(last)) = (key.first(), key.last()) else {
            return Named::Unknown;
        };
        let imported = self.scope.named(first);
        let root = imported.and_then(|path| path.first()).unwrap_or(first);
        let of_std = std_types::is_std_root(root)
            || imported.is_none() && key.len() == 1 && std_types::is_in_prelude(first);
        // `use std::io::Result as IoResult` is still a `Result`.
        let name = match imported.and_then(|path| path.last()) {
            Some(name) if key.len() == 1 => name,
            _ => last,
        };
        let outside = imported.is_some() || key.len() > 1;
        if of_std {
            Named::Std(name)
        } else if outside && !self.names.is_module(root) {
            Named::Outside
        } else {
            Named::Unknown
        }
    }

    /// The function or the constant that `path` names, when it is one only.
    pub(super) fn item(&self, path: &'a [String]) -> Option<NodeId> {
        let mut key = Vec::new();
        path_key_into(path, self.own_crate(), &mut key);
        match self.resolve(&key, Sort::Function, &mut Vec::new())[..] {
            [one] => Some(one),
            _ => None,
        }
    }

    pub(super) fn is_trait(&self, node: NodeId) -> bool {
        self.names.kind(node) == Some(SymbolKind::Trait)
    }

    pub(super) fn own_crate(&self) -> Option<&'a str> {
        self.graph_file.place().crate_name.as_deref()
    }

    /// The type that `key` goes through, as `Disk` in `Disk::new` or in
    /// `Disk::Full`: its variants and derived methods aren't symbols.
    pub(super) fn owner(&self, key: &[&'a str], expanded: &mut Vec<&'a str>) -> Vec<NodeId> {
        let Some((_, owner)) = key.split_last() else {
            return Vec::new();
        };
        let mut found = self.resolve(owner, Sort::Any, expanded);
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
            && (reference.is_method_call() || !self.is_told(name, *target))
    }

    /// Whether a function called by one name is surely `target`: by a `use`,
    /// or as one of the same file.
    fn is_told(&self, name: &str, target: NodeId) -> bool {
        self.scope.named(name).is_some() || self.is_function_beside(target)
    }

    /// Whether `node` is a function, not a method, of the source's file.
    fn is_function_beside(&self, node: NodeId) -> bool {
        let symbol = self.graph_file.symbols.get(node.symbol as usize);
        node.file == self.file && symbol.is_some_and(|found| found.kind == SymbolKind::Fn)
    }

    /// Same-file candidates sharing the most scope with the source.
    fn in_file(&self, key: &[&str], sort: Sort) -> Vec<NodeId> {
        let mut iter = self.names.matching_in_file(self.file, key, sort);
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
    fn imported(
        &self,
        key: &[&'a str],
        sort: Sort,
        expanded: &mut Vec<&'a str>,
    ) -> Option<Vec<NodeId>> {
        if let Some(import_path) = key.first().and_then(|first| self.scope.named(first)) {
            if let Some(whole) = self.scope.named_whole(key[0]) {
                join_strs(whole, &key[1..], expanded);
                let found = self.across(expanded, sort);
                if !found.is_empty() {
                    return Some(found);
                }
            }
            join_strs(import_path, &key[1..], expanded);
            return Some(self.across(expanded, sort));
        }
        if !self.scope.has_globs() {
            return None;
        }
        let mut found = Vec::new();
        for glob_path in self.scope.whole_globs() {
            join_strs(glob_path, key, expanded);
            found.extend(self.across(expanded, sort));
        }
        if !found.is_empty() {
            return Some(bounded(dedup(found)));
        }
        for glob_path in self.scope.globs() {
            join_strs(glob_path, key, expanded);
            found.extend(self.across(expanded, sort));
        }
        (!found.is_empty()).then(|| bounded(dedup(found)))
    }

    /// Candidates in the source's crate, else anywhere in the tree, else
    /// through the `use` items of the modules that `key` goes through.
    fn across(&self, key: &[&'a str], sort: Sort) -> Vec<NodeId> {
        let found = self.names.across(self.file, key, sort);
        if found.is_empty() {
            return bounded(dedup(self.reexports.follow(self.names, key, sort)));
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
