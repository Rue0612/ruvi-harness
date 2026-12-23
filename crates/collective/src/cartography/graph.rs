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

use super::ambient::{Ambient, ambient_use};
use super::names::{
    CrateNames, FilePlace, ends_with, in_scope, path_key, qualname_segments, shared_scope,
};
use super::refs::{FileRefs, Import, RefKind, SymbolRef};
use super::symbol::{FileSymbols, QUALNAME_SEPARATOR, SymbolKind, SymbolRecord};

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

/// The resolved graph of one tree.
#[derive(Clone, Debug, Default)]
pub struct SymbolGraph {
    files: Vec<GraphFile>,
    edges: Vec<Edge>,
    incoming: HashMap<NodeId, Vec<usize>>,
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
            graph.add_contains(file_id, file);
            for reference in &refs.refs {
                graph.add_reference(&names, file_id, file, &refs.imports, reference);
            }
        }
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
        let Some(file) = self.files.iter().position(|file| file.path == path) else {
            return Vec::new();
        };
        self.files[file]
            .symbols
            .iter()
            .enumerate()
            .filter(|(_, symbol)| symbol.qualname == qualname)
            .map(|(symbol, _)| NodeId {
                file: node_part(file),
                symbol: node_part(symbol),
            })
            .collect()
    }

    /// The edges that point at `node`.
    pub fn incoming(&self, node: NodeId) -> impl Iterator<Item = &Edge> {
        self.incoming
            .get(&node)
            .into_iter()
            .flatten()
            .map(|&edge| &self.edges[edge])
    }

    fn push(&mut self, edge: Edge) {
        self.incoming
            .entry(edge.to)
            .or_default()
            .push(self.edges.len());
        self.edges.push(edge);
    }

    fn add_contains(&mut self, file: u32, graph_file: &GraphFile) {
        let mut by_qualname: HashMap<&str, Vec<u32>> = HashMap::new();
        for (index, symbol) in graph_file.symbols.iter().enumerate() {
            by_qualname
                .entry(symbol.qualname.as_str())
                .or_default()
                .push(node_part(index));
        }
        for (index, symbol) in graph_file.symbols.iter().enumerate() {
            let Some(parent) = parent_qualname(&symbol.qualname) else {
                continue;
            };
            for &container in by_qualname.get(parent).into_iter().flatten() {
                self.push(Edge {
                    from: NodeId {
                        file,
                        symbol: container,
                    },
                    to: NodeId {
                        file,
                        symbol: node_part(index),
                    },
                    kind: EdgeKind::Contains,
                    ambiguous: false,
                });
            }
        }
    }

    fn add_reference(
        &mut self,
        names: &NameIndex,
        file: u32,
        graph_file: &GraphFile,
        imports: &[Import],
        reference: &SymbolRef,
    ) {
        let Some(source) = graph_file.symbols.get(reference.from as usize) else {
            return;
        };
        let from = NodeId {
            file,
            symbol: reference.from,
        };
        let lookup = Lookup {
            names,
            file,
            graph_file,
            imports,
            source,
        };
        let targets = lookup.resolve(&reference.path);
        if let Some(found) = lookup.ambient(&reference.path, targets.is_empty()) {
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

/// Every symbol's full name, indexed by its last segment.
struct NameIndex {
    by_last: HashMap<String, Vec<(NodeId, Vec<String>)>>,
    crates: Vec<Option<String>>,
}

impl NameIndex {
    fn new<'a>(files: impl Iterator<Item = &'a GraphFile>) -> Self {
        let mut by_last: HashMap<String, Vec<(NodeId, Vec<String>)>> = HashMap::new();
        let mut crates = Vec::new();
        for (file_index, file) in files.enumerate() {
            crates.push(file.place.crate_name.clone());
            for (symbol_index, symbol) in file.symbols.iter().enumerate() {
                // Nothing calls a module or uses it as a type, and its name
                // is often a method's too (`text.parse()`).
                if symbol.kind == SymbolKind::Mod {
                    continue;
                }
                let full = file.place.full_name(&symbol.qualname);
                let Some(last) = full.last().cloned() else {
                    continue;
                };
                let node = NodeId {
                    file: node_part(file_index),
                    symbol: node_part(symbol_index),
                };
                by_last.entry(last).or_default().push((node, full));
            }
        }
        Self { by_last, crates }
    }

    /// Nodes whose full name ends with `key`.
    fn matching(&self, key: &[String]) -> impl Iterator<Item = NodeId> {
        key.last()
            .and_then(|last| self.by_last.get(last))
            .into_iter()
            .flatten()
            .filter(move |(_, full)| ends_with(full, key))
            .map(|(node, _)| *node)
    }
}

/// The resolution of one reference from one symbol.
struct Lookup<'a> {
    names: &'a NameIndex,
    file: u32,
    graph_file: &'a GraphFile,
    imports: &'a [Import],
    source: &'a SymbolRecord,
}

impl Lookup<'_> {
    fn resolve(&self, path: &[String]) -> Vec<NodeId> {
        let own_crate = self.graph_file.place.crate_name.as_deref();
        let key = path_key(path, own_crate);
        if key.is_empty() {
            return Vec::new();
        }
        let local = self.in_file(&key);
        if !local.is_empty() {
            return local;
        }
        if let Some(imported) = self.imported(&key, own_crate) {
            return imported;
        }
        self.across(&key)
    }

    /// Same-file candidates sharing the most scope with the source.
    fn in_file(&self, key: &[String]) -> Vec<NodeId> {
        let candidates: Vec<(NodeId, usize)> = self
            .names
            .matching(key)
            .filter(|node| node.file == self.file)
            .filter_map(|node| {
                let symbol = self.graph_file.symbols.get(node.symbol as usize)?;
                Some((node, shared_scope(&symbol.qualname, &self.source.qualname)))
            })
            .collect();
        let best = candidates.iter().map(|(_, shared)| *shared).max();
        bounded(
            candidates
                .into_iter()
                .filter(|(_, shared)| Some(*shared) == best)
                .map(|(node, _)| node)
                .collect(),
        )
    }

    /// The `use` items the source can see.
    fn visible_imports(&self) -> impl Iterator<Item = &Import> {
        self.imports
            .iter()
            .filter(|import| in_scope(&self.source.qualname, &import.scope))
    }

    fn ambient(&self, path: &[String], unresolved: bool) -> Option<Ambient> {
        let own_crate = self.graph_file.place.crate_name.as_deref();
        let key = path_key(path, own_crate);
        ambient_use(&key, self.visible_imports(), own_crate, unresolved)
    }

    /// Candidates through a `use` visible from the source: a named import
    /// whose alias is the key's first segment, else glob imports.
    fn imported(&self, key: &[String], own_crate: Option<&str>) -> Option<Vec<NodeId>> {
        let mut globs = Vec::new();
        for import in self.visible_imports() {
            if import.is_glob() {
                globs.push(import);
            } else if key.first() == Some(&import.alias) {
                let mut expanded = path_key(&import.path, own_crate);
                expanded.extend(key[1..].iter().cloned());
                return Some(self.across(&expanded));
            }
        }
        let found: Vec<NodeId> = globs
            .into_iter()
            .flat_map(|glob| {
                let mut expanded = path_key(&glob.path, own_crate);
                expanded.extend(key.iter().cloned());
                self.across(&expanded)
            })
            .collect();
        (!found.is_empty()).then(|| bounded(dedup(found)))
    }

    /// Candidates in the source's crate, else anywhere in the tree.
    fn across(&self, key: &[String]) -> Vec<NodeId> {
        let all: Vec<NodeId> = self.names.matching(key).collect();
        let own = &self.graph_file.place.crate_name;
        let same_crate: Vec<NodeId> = all
            .iter()
            .copied()
            .filter(|node| self.crate_of(*node) == own.as_deref())
            .collect();
        bounded(if same_crate.is_empty() {
            all
        } else {
            same_crate
        })
    }

    fn crate_of(&self, node: NodeId) -> Option<&str> {
        self.names.crates.get(node.file as usize)?.as_deref()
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
