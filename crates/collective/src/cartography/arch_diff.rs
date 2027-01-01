//! Architectural diff (design §4): what changed between the graphs of two
//! trees, keyed by `(path, qualname, kind)` so it does not depend on node
//! numbering. Symbols that share a key in one file (`cfg` variants) are one
//! entry, as their anchors are refused anyway.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::graph::{EdgeKind, NodeId, SymbolGraph};
use super::names::qualname_segments;
use super::symbol::SymbolKind;

/// A symbol's identity across trees.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SymbolKey {
    /// Repository path.
    pub path: String,
    /// File-local qualname.
    pub qualname: String,
    /// Harness kind.
    pub kind: SymbolKind,
}

/// A dependency's identity across trees.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EdgeKey {
    /// The symbol that names the target.
    pub from: SymbolKey,
    /// Why.
    pub kind: EdgeKind,
    /// The named symbol.
    pub to: SymbolKey,
}

/// What symbols changed from one tree's graph to another's, without edge diffs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SymbolDiff {
    /// Symbols only in the new tree.
    pub added_symbols: BTreeSet<SymbolKey>,
    /// Symbols only in the old tree.
    pub removed_symbols: BTreeSet<SymbolKey>,
    /// Symbols in both whose content hash differs.
    pub changed_symbols: BTreeSet<SymbolKey>,
    /// Added symbols that are a removed one in another place, with the same
    /// tokens and the same dependencies: the new key and the old one. Both stay in `added_symbols`
    /// and `removed_symbols`.
    pub moved_symbols: BTreeMap<SymbolKey, SymbolKey>,
}

impl SymbolDiff {
    /// Whether no symbols were added, removed, or changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added_symbols.is_empty()
            && self.removed_symbols.is_empty()
            && self.changed_symbols.is_empty()
    }
}

/// What changed from one tree's graph to another's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArchDiff {
    /// Symbols only in the new tree.
    pub added_symbols: BTreeSet<SymbolKey>,
    /// Symbols only in the old tree.
    pub removed_symbols: BTreeSet<SymbolKey>,
    /// Symbols in both whose content hash differs.
    pub changed_symbols: BTreeSet<SymbolKey>,
    /// Added symbols that are a removed one in another place, with the same
    /// tokens and the same dependencies: the new key and the old one. Both stay in `added_symbols`
    /// and `removed_symbols`.
    pub moved_symbols: BTreeMap<SymbolKey, SymbolKey>,
    /// Dependencies only in the new tree.
    pub added_edges: BTreeSet<EdgeKey>,
    /// Dependencies only in the old tree.
    pub removed_edges: BTreeSet<EdgeKey>,
}

impl ArchDiff {
    /// Whether nothing changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added_symbols.is_empty()
            && self.removed_symbols.is_empty()
            && self.changed_symbols.is_empty()
            && self.added_edges.is_empty()
            && self.removed_edges.is_empty()
    }
}

/// Borrowed identity of a symbol inside a [`SymbolGraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct SymbolKeyRef<'a> {
    path: &'a str,
    qualname: &'a str,
    kind: SymbolKind,
}

impl SymbolKeyRef<'_> {
    fn to_owned(self) -> SymbolKey {
        SymbolKey {
            path: self.path.to_owned(),
            qualname: self.qualname.to_owned(),
            kind: self.kind,
        }
    }
}

/// Borrowed identity of a dependency inside a [`SymbolGraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct EdgeKeyRef<'a> {
    from: SymbolKeyRef<'a>,
    kind: EdgeKind,
    to: SymbolKeyRef<'a>,
}

impl EdgeKeyRef<'_> {
    fn to_owned(self) -> EdgeKey {
        EdgeKey {
            from: self.from.to_owned(),
            kind: self.kind,
            to: self.to.to_owned(),
        }
    }
}

/// Hashes behind one symbol key: usually one, or several distinct hashes for
/// `cfg` variants. `Many` always holds at least two distinct hashes so derived
/// equality matches set equality.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SymbolHashes<'a> {
    One(&'a str),
    Many(BTreeSet<&'a str>),
}

impl<'a> SymbolHashes<'a> {
    fn insert(&mut self, hash: &'a str) {
        match self {
            Self::One(existing) => {
                if *existing != hash {
                    *self = Self::Many(BTreeSet::from([*existing, hash]));
                }
            }
            Self::Many(set) => {
                set.insert(hash);
            }
        }
    }
}

impl SymbolGraph {
    /// The symbol-only diff from `self` (old) to `new`, skipping edge diffing.
    #[must_use]
    pub fn symbol_diff(&self, new: &Self) -> SymbolDiff {
        symbol_diff_borrowed(self, new)
    }

    /// The architectural diff from `self` (old) to `new`.
    #[must_use]
    pub fn arch_diff(&self, new: &Self) -> ArchDiff {
        let symbols = self.symbol_diff(new);
        let (added_edges, removed_edges) = edge_diff_borrowed(self, new);
        ArchDiff {
            added_symbols: symbols.added_symbols,
            removed_symbols: symbols.removed_symbols,
            changed_symbols: symbols.changed_symbols,
            moved_symbols: symbols.moved_symbols,
            added_edges,
            removed_edges,
        }
    }

    /// The key of `node`.
    #[must_use]
    pub fn key(&self, node: NodeId) -> Option<SymbolKey> {
        self.key_ref(node).map(SymbolKeyRef::to_owned)
    }

    /// Borrowed key of `node`.
    fn key_ref(&self, node: NodeId) -> Option<SymbolKeyRef<'_>> {
        let (file, symbol) = self.symbol(node)?;
        Some(SymbolKeyRef {
            path: file.path.as_str(),
            qualname: symbol.qualname.as_str(),
            kind: symbol.kind,
        })
    }

    /// Every symbol key and the hashes behind it (several for `cfg`
    /// variants), borrowed from `self`.
    fn symbol_hashes(&self) -> HashMap<SymbolKeyRef<'_>, SymbolHashes<'_>> {
        let capacity: usize = self.files().iter().map(|file| file.symbols.len()).sum();
        let mut hashes: HashMap<SymbolKeyRef<'_>, SymbolHashes<'_>> =
            HashMap::with_capacity(capacity);
        for file in self.files() {
            let path = file.path.as_str();
            for symbol in &file.symbols {
                let key = SymbolKeyRef {
                    path,
                    qualname: symbol.qualname.as_str(),
                    kind: symbol.kind,
                };
                let hash = symbol.hash.as_str();
                hashes
                    .entry(key)
                    .and_modify(|existing| existing.insert(hash))
                    .or_insert(SymbolHashes::One(hash));
            }
        }
        hashes
    }

    /// Every resolved edge as a borrowed key set.
    fn edge_key_refs(&self) -> HashSet<EdgeKeyRef<'_>> {
        let mut edges = HashSet::with_capacity(self.edges().len());
        for edge in self.edges() {
            let (Some(from), Some(to)) = (self.key_ref(edge.from), self.key_ref(edge.to)) else {
                continue;
            };
            edges.insert(EdgeKeyRef {
                from,
                kind: edge.kind,
                to,
            });
        }
        edges
    }
}

/// Computes a [`SymbolDiff`] using borrowed keys and hashes from both graphs,
/// materializing owned [`SymbolKey`]s only for diffed symbols.
fn symbol_diff_borrowed<'a>(old: &'a SymbolGraph, new: &'a SymbolGraph) -> SymbolDiff {
    let old_symbols = old.symbol_hashes();
    let new_symbols = new.symbol_hashes();
    let added_refs = keys_only_in(&new_symbols, &old_symbols);
    let removed_refs = keys_only_in(&old_symbols, &new_symbols);
    let moved_symbols = if added_refs.is_empty() || removed_refs.is_empty() {
        BTreeMap::new()
    } else {
        let same_tokens = moved(
            &by_only_hash(&added_refs, &new_symbols),
            &by_only_hash(&removed_refs, &old_symbols),
        );
        same_uses(&same_tokens, old, new)
    };
    let changed_symbols = old_symbols
        .iter()
        .filter(|(key, hash)| new_symbols.get(*key).is_some_and(|new_h| new_h != *hash))
        .map(|(&key, _)| key.to_owned())
        .collect();
    SymbolDiff {
        added_symbols: added_refs.into_iter().map(SymbolKeyRef::to_owned).collect(),
        removed_symbols: removed_refs
            .into_iter()
            .map(SymbolKeyRef::to_owned)
            .collect(),
        changed_symbols,
        moved_symbols,
    }
}

/// Computes `(added_edges, removed_edges)` using borrowed edge keys.
fn edge_diff_borrowed<'a>(
    old: &'a SymbolGraph,
    new: &'a SymbolGraph,
) -> (BTreeSet<EdgeKey>, BTreeSet<EdgeKey>) {
    let old_edges = old.edge_key_refs();
    let new_edges = new.edge_key_refs();
    let added_edges = new_edges
        .difference(&old_edges)
        .copied()
        .map(EdgeKeyRef::to_owned)
        .collect();
    let removed_edges = old_edges
        .difference(&new_edges)
        .copied()
        .map(EdgeKeyRef::to_owned)
        .collect();
    (added_edges, removed_edges)
}

/// Keys of `left` that `right` lacks.
fn keys_only_in<'a, V>(
    left: &HashMap<SymbolKeyRef<'a>, V>,
    right: &HashMap<SymbolKeyRef<'a>, V>,
) -> Vec<SymbolKeyRef<'a>> {
    left.keys()
        .copied()
        .filter(|key| !right.contains_key(key))
        .collect()
}

/// The symbols of `keys` with a single hash, by kind and that hash. A hash
/// that several of them share (or that belongs to a multi-variant `cfg` key)
/// maps to `None`: they cannot be told apart.
fn by_only_hash<'a>(
    keys: &[SymbolKeyRef<'a>],
    hashes: &HashMap<SymbolKeyRef<'a>, SymbolHashes<'a>>,
) -> HashMap<(SymbolKind, &'a str), Option<SymbolKeyRef<'a>>> {
    let mut found = HashMap::with_capacity(keys.len());
    for &key in keys {
        let Some(own) = hashes.get(&key) else {
            continue;
        };
        match own {
            SymbolHashes::One(hash) => {
                found
                    .entry((key.kind, *hash))
                    .and_modify(|only| *only = None)
                    .or_insert(Some(key));
            }
            SymbolHashes::Many(set) => {
                for &hash in set {
                    found.insert((key.kind, hash), None);
                }
            }
        }
    }
    found
}

/// Pairs each added symbol with the removed one it was, when exactly one of
/// each has that hash and both have the same name inside the same owner.
fn moved<'a>(
    added: &HashMap<(SymbolKind, &'a str), Option<SymbolKeyRef<'a>>>,
    removed: &HashMap<(SymbolKind, &'a str), Option<SymbolKeyRef<'a>>>,
) -> HashMap<SymbolKeyRef<'a>, SymbolKeyRef<'a>> {
    added
        .iter()
        .filter_map(|(hash, new)| {
            let (new, old) = ((*new)?, (*removed.get(hash)?)?);
            same_name(new, old).then_some((new, old))
        })
        .collect()
}

/// Whether two symbols end in the same name. A method also needs the same
/// owner: its hash leaves the type out, and `self` means another thing there.
fn same_name(a: SymbolKeyRef<'_>, b: SymbolKeyRef<'_>) -> bool {
    fn tail(key: SymbolKeyRef<'_>, depth: usize) -> Vec<&str> {
        let segments: Vec<&str> = qualname_segments(key.qualname).collect();
        let from = segments.len().saturating_sub(depth);
        segments[from..].to_vec()
    }
    let depth = if a.kind == SymbolKind::Method { 2 } else { 1 };
    tail(a, depth) == tail(b, depth)
}

/// The pairs whose names still lead to the same symbols, moved ones
/// included. The same tokens can mean something else in another module.
fn same_uses<'a>(
    pairs: &HashMap<SymbolKeyRef<'a>, SymbolKeyRef<'a>>,
    old: &'a SymbolGraph,
    new: &'a SymbolGraph,
) -> BTreeMap<SymbolKey, SymbolKey> {
    if pairs.is_empty() {
        return BTreeMap::new();
    }
    pairs
        .iter()
        .filter(|&(&new_key, &old_key)| {
            let now = uses_of(new, new_key, |to| pairs.get(&to).copied().unwrap_or(to));
            let before = uses_of(old, old_key, |to| to);
            now == before
        })
        .map(|(&new_key, &old_key)| (new_key.to_owned(), old_key.to_owned()))
        .collect()
}

/// What `key` uses in `graph`, nesting left out, with every target renamed by
/// `as_old`.
fn uses_of<'a>(
    graph: &'a SymbolGraph,
    key: SymbolKeyRef<'a>,
    as_old: impl Fn(SymbolKeyRef<'a>) -> SymbolKeyRef<'a>,
) -> HashSet<(EdgeKind, SymbolKeyRef<'a>)> {
    let mut found = HashSet::new();
    for node in graph.find(key.path, key.qualname) {
        let Some((_, symbol)) = graph.symbol(node) else {
            continue;
        };
        if symbol.kind != key.kind {
            continue;
        }
        for edge in graph.outgoing(node) {
            if edge.kind == EdgeKind::Contains {
                continue;
            }
            if let Some(to) = graph.key_ref(edge.to) {
                found.insert((edge.kind, as_old(to)));
            }
        }
    }
    found
}
