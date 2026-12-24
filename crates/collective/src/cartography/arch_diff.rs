//! Architectural diff (design §4): what changed between the graphs of two
//! trees, keyed by `(path, qualname, kind)` so it does not depend on node
//! numbering. Symbols that share a key in one file (`cfg` variants) are one
//! entry, as their anchors are refused anyway.

use std::collections::{BTreeMap, BTreeSet};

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

impl SymbolGraph {
    /// The architectural diff from `self` (old) to `new`.
    #[must_use]
    pub fn arch_diff(&self, new: &Self) -> ArchDiff {
        let old_symbols = self.symbol_hashes();
        let new_symbols = new.symbol_hashes();
        let old_edges = self.edge_keys();
        let new_edges = new.edge_keys();
        let added_symbols = keys_only_in(&new_symbols, &old_symbols);
        let removed_symbols = keys_only_in(&old_symbols, &new_symbols);
        let same_tokens = moved(
            &by_only_hash(&added_symbols, &new_symbols),
            &by_only_hash(&removed_symbols, &old_symbols),
        );
        let moved_symbols = same_uses(same_tokens, &new_edges, &old_edges);
        ArchDiff {
            moved_symbols,
            added_symbols,
            removed_symbols,
            changed_symbols: old_symbols
                .iter()
                .filter(|(key, hash)| new_symbols.get(*key).is_some_and(|new| new != *hash))
                .map(|(key, _)| key.clone())
                .collect(),
            added_edges: new_edges.difference(&old_edges).cloned().collect(),
            removed_edges: old_edges.difference(&new_edges).cloned().collect(),
        }
    }

    /// The key of `node`.
    #[must_use]
    pub fn key(&self, node: NodeId) -> Option<SymbolKey> {
        let (file, symbol) = self.symbol(node)?;
        Some(SymbolKey {
            path: file.path.clone(),
            qualname: symbol.qualname.clone(),
            kind: symbol.kind,
        })
    }

    /// Every symbol key and the hashes behind it (several for `cfg`
    /// variants).
    fn symbol_hashes(&self) -> BTreeMap<SymbolKey, BTreeSet<String>> {
        let mut hashes: BTreeMap<SymbolKey, BTreeSet<String>> = BTreeMap::new();
        for file in self.files() {
            for symbol in &file.symbols {
                let key = SymbolKey {
                    path: file.path.clone(),
                    qualname: symbol.qualname.clone(),
                    kind: symbol.kind,
                };
                hashes
                    .entry(key)
                    .or_default()
                    .insert(symbol.hash.as_str().to_owned());
            }
        }
        hashes
    }

    fn edge_keys(&self) -> BTreeSet<EdgeKey> {
        self.edges()
            .iter()
            .filter_map(|edge| {
                Some(EdgeKey {
                    from: self.key(edge.from)?,
                    kind: edge.kind,
                    to: self.key(edge.to)?,
                })
            })
            .collect()
    }
}

/// Keys of `left` that `right` lacks.
fn keys_only_in<V>(
    left: &BTreeMap<SymbolKey, V>,
    right: &BTreeMap<SymbolKey, V>,
) -> BTreeSet<SymbolKey> {
    left.keys()
        .filter(|key| !right.contains_key(*key))
        .cloned()
        .collect()
}

/// The symbols of `keys` with a single hash, by kind and that hash. A hash
/// that several of them share maps to `None`: they cannot be told apart.
fn by_only_hash<'a>(
    keys: &'a BTreeSet<SymbolKey>,
    hashes: &'a BTreeMap<SymbolKey, BTreeSet<String>>,
) -> BTreeMap<(SymbolKind, &'a str), Option<&'a SymbolKey>> {
    let mut found = BTreeMap::new();
    for key in keys {
        let Some(own) = hashes.get(key) else {
            continue;
        };
        for hash in own {
            found
                .entry((key.kind, hash.as_str()))
                .and_modify(|only| *only = None)
                .or_insert((own.len() == 1).then_some(key));
        }
    }
    found
}

/// Pairs each added symbol with the removed one it was, when exactly one of
/// each has that hash and both have the same name inside the same owner.
fn moved(
    added: &BTreeMap<(SymbolKind, &str), Option<&SymbolKey>>,
    removed: &BTreeMap<(SymbolKind, &str), Option<&SymbolKey>>,
) -> BTreeMap<SymbolKey, SymbolKey> {
    added
        .iter()
        .filter_map(|(hash, new)| {
            let (new, old) = ((*new)?, (*removed.get(hash)?)?);
            same_name(new, old).then(|| (new.clone(), old.clone()))
        })
        .collect()
}

/// Whether two symbols end in the same name. A method also needs the same
/// owner: its hash leaves the type out, and `self` means another thing there.
fn same_name(a: &SymbolKey, b: &SymbolKey) -> bool {
    let depth = if a.kind == SymbolKind::Method { 2 } else { 1 };
    let tail = |key: &SymbolKey| -> Vec<String> {
        let segments: Vec<&str> = qualname_segments(&key.qualname).collect();
        let from = segments.len().saturating_sub(depth);
        segments[from..].iter().map(|s| (*s).to_owned()).collect()
    };
    tail(a) == tail(b)
}

/// The pairs whose names still lead to the same symbols, moved ones
/// included. The same tokens can mean something else in another module.
fn same_uses(
    pairs: BTreeMap<SymbolKey, SymbolKey>,
    new_edges: &BTreeSet<EdgeKey>,
    old_edges: &BTreeSet<EdgeKey>,
) -> BTreeMap<SymbolKey, SymbolKey> {
    let now = uses(new_edges, |to| pairs.get(to).unwrap_or(to));
    let before = uses(old_edges, |to| to);
    let same: BTreeSet<SymbolKey> = pairs
        .iter()
        .filter(|(new, old)| now.get(new) == before.get(old))
        .map(|(new, _)| new.clone())
        .collect();
    pairs
        .into_iter()
        .filter(|(new, _)| same.contains(new))
        .collect()
}

/// What each symbol uses, nesting left out, with every target renamed by
/// `as_old`.
fn uses<'a>(
    edges: &'a BTreeSet<EdgeKey>,
    as_old: impl Fn(&'a SymbolKey) -> &'a SymbolKey,
) -> BTreeMap<&'a SymbolKey, BTreeSet<(EdgeKind, &'a SymbolKey)>> {
    let mut found: BTreeMap<&SymbolKey, BTreeSet<(EdgeKind, &SymbolKey)>> = BTreeMap::new();
    for edge in edges.iter().filter(|e| e.kind != EdgeKind::Contains) {
        found
            .entry(&edge.from)
            .or_default()
            .insert((edge.kind, as_old(&edge.to)));
    }
    found
}
