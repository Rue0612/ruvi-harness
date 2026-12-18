//! Architectural diff (design §4): what changed between the graphs of two
//! trees, keyed by `(path, qualname, kind)` so it does not depend on node
//! numbering. Symbols that share a key in one file (`cfg` variants) are one
//! entry, as their anchors are refused anyway.

use std::collections::{BTreeMap, BTreeSet};

use super::graph::{EdgeKind, NodeId, SymbolGraph};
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
        ArchDiff {
            added_symbols: keys_only_in(&new_symbols, &old_symbols),
            removed_symbols: keys_only_in(&old_symbols, &new_symbols),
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
