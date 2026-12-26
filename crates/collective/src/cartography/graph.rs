//! The symbol graph of one tree (design §4, Graph and blast radius).
//!
//! Nodes are the symbols of every file. Edges come from the raw references
//! of [`refs`](super::refs), resolved **by name**: symbols of the same file
//! first (nearest scope wins), then the file's `use` imports, then a match
//! across the crate, then across the tree. A name with several candidates
//! keeps an edge to each, marked ambiguous; a name with none is counted as
//! unresolved. `contains` edges follow from qualname nesting.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use super::ambient::{Ambient, ambient_with_expanded, join_strs};
use super::index::{ExpandedImports, ImportScopes, NameIndex, ScopeView};
use super::names::{CrateNames, FilePlace, path_key_into, qualname_segments, shared_scope};
use super::refs::{FileRefs, RefKind, SymbolRef};
use super::symbol::{FileSymbols, QUALNAME_SEPARATOR, SymbolRecord};

/// Candidates one name may resolve to before it counts as too common to
/// mean anything (a method name such as `new`), and stays unresolved.
pub const MAX_CANDIDATES: usize = 16;

/// A symbol: the index of its file in the graph and of the symbol in that
/// file's list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NodeId {
    /// Index into [`SymbolGraph::files`].
    pub file: u32,
    /// Index into that file's symbols.
    pub symbol: u32,
}

/// Why one symbol depends on another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    /// The source calls the target.
    Calls,
    /// The source names the target as a type or trait bound.
    ReferencesType,
    /// The source (an `impl`) implements the target trait.
    Implements,
    /// The source's qualname directly encloses the target's.
    Contains,
}

impl From<RefKind> for EdgeKind {
    fn from(kind: RefKind) -> Self {
        match kind {
            RefKind::Calls => Self::Calls,
            RefKind::ReferencesType => Self::ReferencesType,
            RefKind::Implements => Self::Implements,
        }
    }
}

/// One resolved dependency.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Edge {
    /// The symbol that names the target.
    pub from: NodeId,
    /// The named symbol.
    pub to: NodeId,
    /// Why.
    pub kind: EdgeKind,
    /// The name had other candidates too.
    pub ambiguous: bool,
}

/// How many references found their target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coverage {
    /// References with exactly one target.
    pub resolved: usize,
    /// References kept with several targets.
    pub ambiguous: usize,
    /// References with no target in the tree (often outside crates), or more
    /// than [`MAX_CANDIDATES`].
    pub unresolved: usize,
}

/// One file of the graph.
#[derive(Clone, Debug)]
pub struct GraphFile {
    /// Repository path.
    pub path: String,
    /// Its symbols, in the order of its symbol list.
    pub symbols: Vec<SymbolRecord>,
    place: FilePlace,
}

impl GraphFile {
    pub(super) fn place(&self) -> &FilePlace {
        &self.place
    }
}

/// The resolved graph of one tree.
#[derive(Clone, Debug, Default)]
pub struct SymbolGraph {
    files: Vec<GraphFile>,
    edges: Vec<Edge>,
    incoming: HashMap<NodeId, Vec<usize>>,
    outgoing: HashMap<NodeId, Vec<usize>>,
    by_path: HashMap<String, HashMap<String, Vec<NodeId>>>,
    ambient: HashMap<NodeId, BTreeSet<Ambient>>,
    coverage: Coverage,
}

/// The input of one file: its checked symbols and references.
pub type FileInput<'a> = (&'a FileSymbols, &'a FileRefs);

impl SymbolGraph {
    /// Resolves the references of `files` into a graph. References must
    /// have been checked with [`validate_refs`](super::refs::validate_refs)
    /// against their file's symbols; any that point past a file's symbol
    /// list are ignored.
    #[must_use]
    pub fn build(files: &[FileInput<'_>]) -> Self {
        Self::build_with_crates(files, &CrateNames::new())
    }

    /// Like [`build`](Self::build), with the names the crates give
    /// themselves. Without them, `tests/` of a crate at the repository root
    /// reaches none of its functions.
    #[must_use]
    pub fn build_with_crates(files: &[FileInput<'_>], crates: &CrateNames) -> Self {
        let files: Vec<(GraphFile, &FileRefs)> = files
            .iter()
            .map(|(symbols, refs)| {
                let file = GraphFile {
                    path: symbols.path().to_owned(),
                    symbols: symbols.symbols().to_vec(),
                    place: FilePlace::of(symbols.path(), crates),
                };
                (file, *refs)
            })
            .collect();
        let names = NameIndex::new(files.iter().map(|(file, _)| file));
        let mut graph = Self::default();
        for (index, (file, refs)) in files.iter().enumerate() {
            let file_id = node_part(index);
            graph.index_and_add_contains(file_id, file);
            let expanded_imports =
                ExpandedImports::new(&refs.imports, file.place.crate_name.as_deref());
            let mut import_scopes = ImportScopes::new(&refs.imports);
            let mut scratch = RefScratch::default();
            for reference in &refs.refs {
                let Some(source) = file.symbols.get(reference.from as usize) else {
                    continue;
                };
                let scope = import_scopes.view_for(&source.qualname, &expanded_imports);
                let lookup = Lookup {
                    names: &names,
                    file: file_id,
                    graph_file: file,
                    scope,
                    source,
                };
                graph.add_reference(&lookup, reference, &mut scratch);
            }
        }
        drop(names);
        graph.files = files.into_iter().map(|(file, _)| file).collect();
        graph
    }

    /// The files, indexed by [`NodeId::file`].
    #[must_use]
    pub fn files(&self) -> &[GraphFile] {
        &self.files
    }

    /// Every symbol, in file order.
    pub fn nodes(&self) -> impl Iterator<Item = NodeId> {
        self.files
            .iter()
            .enumerate()
            .flat_map(|(file, graph_file)| {
                (0..graph_file.symbols.len()).map(move |symbol| NodeId {
                    file: node_part(file),
                    symbol: node_part(symbol),
                })
            })
    }

    /// Every resolved edge.
    #[must_use]
    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    /// How many references were resolved, ambiguous or unresolved.
    #[must_use]
    pub fn coverage(&self) -> Coverage {
        self.coverage
    }

    /// What `node` names that reaches outside the program.
    pub fn ambient(&self, node: NodeId) -> impl Iterator<Item = Ambient> {
        self.ambient.get(&node).into_iter().flatten().copied()
    }

    /// The symbol behind `node`, if it exists.
    #[must_use]
    pub fn symbol(&self, node: NodeId) -> Option<(&GraphFile, &SymbolRecord)> {
        let file = self.files.get(usize::try_from(node.file).ok()?)?;
        let symbol = file.symbols.get(usize::try_from(node.symbol).ok()?)?;
        Some((file, symbol))
    }

    /// The nodes of `path` named `qualname` (several for `cfg` variants or
    /// an `impl` beside its type).
    #[must_use]
    pub fn find(&self, path: &str, qualname: &str) -> Vec<NodeId> {
        self.by_path
            .get(path)
            .and_then(|by_qualname| by_qualname.get(qualname))
            .cloned()
            .unwrap_or_default()
    }

    /// The edges that point at `node`.
    pub fn incoming(&self, node: NodeId) -> impl Iterator<Item = &Edge> {
        self.incoming
            .get(&node)
            .into_iter()
            .flatten()
            .map(|&edge| &self.edges[edge])
    }

    /// The edges that start at `node`.
    pub fn outgoing(&self, node: NodeId) -> impl Iterator<Item = &Edge> {
        self.outgoing_indexed(node).map(|(_, edge)| edge)
    }

    /// The edges that start at `node`, with their index in [`Self::edges`].
    pub fn outgoing_indexed(&self, node: NodeId) -> impl Iterator<Item = (usize, &Edge)> {
        self.outgoing
            .get(&node)
            .into_iter()
            .flatten()
            .map(|&edge| (edge, &self.edges[edge]))
    }

    fn push(&mut self, edge: Edge) {
        let index = self.edges.len();
        self.incoming.entry(edge.to).or_default().push(index);
        self.outgoing.entry(edge.from).or_default().push(index);
        self.edges.push(edge);
    }

    fn index_and_add_contains(&mut self, file: u32, graph_file: &GraphFile) {
        let mut by_qualname: HashMap<String, Vec<NodeId>> = HashMap::new();
        for (index, symbol) in graph_file.symbols.iter().enumerate() {
            let node = NodeId {
                file,
                symbol: node_part(index),
            };
            by_qualname
                .entry(symbol.qualname.clone())
                .or_default()
                .push(node);
        }
        for (index, symbol) in graph_file.symbols.iter().enumerate() {
            let Some(parent) = parent_qualname(&symbol.qualname) else {
                continue;
            };
            let to = NodeId {
                file,
                symbol: node_part(index),
            };
            for &from in by_qualname.get(parent).into_iter().flatten() {
                self.push(Edge {
                    from,
                    to,
                    kind: EdgeKind::Contains,
                    ambiguous: false,
                });
            }
        }
        if !self.by_path.contains_key(&graph_file.path) {
            self.by_path.insert(graph_file.path.clone(), by_qualname);
        }
    }

    fn add_reference<'a>(
        &mut self,
        lookup: &Lookup<'_, '_, 'a>,
        reference: &'a SymbolRef,
        scratch: &mut RefScratch<'a>,
    ) {
        let from = NodeId {
            file: lookup.file,
            symbol: reference.from,
        };
        let own_crate = lookup.graph_file.place.crate_name.as_deref();
        path_key_into(&reference.path, own_crate, &mut scratch.key);
        let targets = lookup.resolve(&scratch.key, &mut scratch.expanded);
        if let Some(found) = lookup.ambient(&scratch.key, targets.is_empty(), &mut scratch.expanded)
        {
            self.ambient.entry(from).or_default().insert(found);
        }
        let ambiguous = targets.len() > 1;
        match targets.len() {
            0 => self.coverage.unresolved += 1,
            1 => self.coverage.resolved += 1,
            _ => self.coverage.ambiguous += 1,
        }
        for to in targets {
            self.push(Edge {
                from,
                to,
                kind: reference.kind.into(),
                ambiguous,
            });
        }
    }
}

/// Reusable borrowed-segment buffers shared across references of one file.
#[derive(Default)]
struct RefScratch<'a> {
    key: Vec<&'a str>,
    expanded: Vec<&'a str>,
}

/// The qualname that directly encloses `qualname`, if any.
fn parent_qualname(qualname: &str) -> Option<&str> {
    let last = qualname_segments(qualname).last()?;
    let parent = qualname.strip_suffix(last)?;
    parent.strip_suffix(QUALNAME_SEPARATOR)
}

/// A `usize` index as a node part. Symbol and file counts are capped far
/// below `u32::MAX`, so saturation never happens on checked input.
fn node_part(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

/// The resolution of one reference from one symbol.
struct Lookup<'s, 'p, 'a> {
    names: &'p NameIndex<'a>,
    file: u32,
    graph_file: &'a GraphFile,
    scope: ScopeView<'s, 'p, 'a>,
    source: &'a SymbolRecord,
}

impl<'a> Lookup<'_, '_, 'a> {
    fn resolve(&self, key: &[&'a str], expanded: &mut Vec<&'a str>) -> Vec<NodeId> {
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

    fn ambient(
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
