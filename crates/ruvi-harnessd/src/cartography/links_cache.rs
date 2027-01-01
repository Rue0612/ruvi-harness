//! Bounded per-repository LRU cache of immutable committed tree link snapshots
//! (`CommittedLinks`), keyed by tree [`ObjectId`].
//!
//! Each entry stores the committed [`TreeIndex`], its precomputed `unindexed`
//! count, whether any blob had a retryable skip, and a lazily initialized
//! [`SymbolGraph`] so repeated `find_uses` calls on a clean worktree return the
//! cached `Arc<SymbolGraph>` directly without re-listing the tree, re-reading
//! manifests, or rebuilding the graph.

use std::mem::size_of;
use std::sync::{Arc, OnceLock};

use collective::cartography::graph::{Edge, NodeId, SymbolGraph};

use super::committed_cache::{
    CommittedTreeCache, CommittedTreeEntry, RepoCommittedTreeCaches, SharedCommittedTreeCache,
};
use super::lru::{ENTRY_OVERHEAD_BYTES, file_refs_cost, file_symbols_cost};
use super::tree::{FileIndex, TreeIndex};
use crate::git_reader::ObjectId;

/// Default byte budget per repository for cached committed tree links and their
/// lazily resolved symbol graphs.
pub const DEFAULT_LINKS_CACHE_BYTES: usize = 64 * 1024 * 1024;

/// Cached committed tree links ([`TreeIndex`]) and its lazily resolved
/// [`SymbolGraph`].
#[derive(Debug)]
pub struct CommittedLinks {
    /// The indexed tree, including its Rust files and crate names.
    pub index: TreeIndex,
    /// Committed Rust files that could not be indexed.
    pub unindexed: usize,
    /// Whether any committed blob had a non-deterministic skip (such as a
    /// missed deadline), so indexing the tree again may find more.
    pub retryable: bool,
    /// Lazily resolved symbol graph for the clean committed tree.
    graph: OnceLock<Arc<SymbolGraph>>,
}

impl CommittedLinks {
    /// Wraps an indexed committed tree, counting its unindexed files and
    /// whether any skipped file is worth retrying.
    #[must_use]
    pub fn from_tree(index: TreeIndex) -> Self {
        let mut unindexed = 0;
        let mut retryable = false;
        for file in index.files.values() {
            if let FileIndex::Skipped(cause) = file {
                unindexed += 1;
                if !cause.is_deterministic() {
                    retryable = true;
                }
            }
        }
        Self {
            index,
            unindexed,
            retryable,
            graph: OnceLock::new(),
        }
    }

    /// Returns the resolved symbol graph for the clean committed tree,
    /// building it once on first call.
    #[must_use]
    pub fn graph(&self) -> Arc<SymbolGraph> {
        Arc::clone(self.graph.get_or_init(|| Arc::new(self.index.graph())))
    }
}

impl CommittedTreeEntry for CommittedLinks {
    const DEFAULT_CAPACITY_BYTES: usize = DEFAULT_LINKS_CACHE_BYTES;
    const SHARED_DEBUG_NAME: &'static str = "SharedTreeLinksCache";
    const REPOS_DEBUG_NAME: &'static str = "RepoTreeLinksCaches";

    fn tree_id(&self) -> ObjectId {
        self.index.tree
    }

    fn is_retryable(&self) -> bool {
        self.retryable
    }

    fn byte_cost(&self) -> usize {
        links_cost(self)
    }
}

/// A byte-bounded least-recently-used cache of [`CommittedLinks`] keyed by
/// tree [`ObjectId`].
pub type TreeLinksCache = CommittedTreeCache<CommittedLinks>;

/// Thread-safe [`TreeLinksCache`] for one repository.
pub type SharedTreeLinksCache = SharedCommittedTreeCache<CommittedLinks>;

/// Per-repository [`SharedTreeLinksCache`] table, keyed by repository objects
/// directory.
pub type RepoTreeLinksCaches = RepoCommittedTreeCaches<CommittedLinks>;

/// Estimates the memory footprint of `links`, accounting for both the
/// committed [`TreeIndex`] and a conservative reserve for its lazily realized
/// [`SymbolGraph`] so daemon memory remains bounded once `graph()` is called.
fn links_cost(links: &CommittedLinks) -> usize {
    let mut index_bytes = 0;
    let mut graph_reserve = size_of::<SymbolGraph>();
    for (path, file) in &links.index.files {
        index_bytes += size_of::<String>() + path.len() + size_of::<FileIndex>();
        if let FileIndex::Symbols { symbols, refs } = file {
            let sym_bytes = file_symbols_cost(symbols);
            index_bytes += sym_bytes + file_refs_cost(refs);
            // Realized SymbolGraph clones FileSymbols into GraphFile, indexes
            // path/qualname in by_path, and stores edges + adjacency lists.
            let edge_count = refs.refs.len() + symbols.symbols().len();
            let by_path_bytes = size_of::<String>()
                + path.len()
                + symbols
                    .symbols()
                    .iter()
                    .map(|s| size_of::<String>() + s.qualname.len() + size_of::<NodeId>())
                    .sum::<usize>();
            let edges_bytes = edge_count * (size_of::<Edge>() + 2 * size_of::<usize>());
            graph_reserve += sym_bytes + by_path_bytes + edges_bytes;
        }
    }
    let crates_bytes: usize = links
        .index
        .crates
        .iter()
        .map(|(dir, name)| 2 * size_of::<String>() + dir.len() + name.len())
        .sum();
    ENTRY_OVERHEAD_BYTES + index_bytes + crates_bytes + graph_reserve
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use collective::cartography::names::CrateNames;
    use collective::cartography::refs::FileRefs;
    use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
    use collective::memory::anchor::TaggedHash;

    use super::{
        CommittedLinks, DEFAULT_LINKS_CACHE_BYTES, RepoTreeLinksCaches, SharedTreeLinksCache,
    };
    use crate::cartography::{BuildCode, FileIndex, SkipCause, TreeIndex};
    use crate::git_reader::{ObjectId, Skipped};

    const HASH: &str =
        "sha256-ast1:3333333333333333333333333333333333333333333333333333333333333333";

    fn id(n: u8) -> ObjectId {
        ObjectId::parse(&format!("{n:02x}").repeat(20)).expect("oid")
    }

    fn sample_links(tree_id: u8, path: &str, skipped: Option<SkipCause>) -> CommittedLinks {
        let sym = SymbolRecord {
            qualname: "f".to_owned(),
            kind: SymbolKind::Fn,
            hash: TaggedHash::parse(HASH).expect("hash"),
            lines: LineSpan { start: 1, end: 2 },
        };
        let mut files = BTreeMap::new();
        files.insert(
            path.to_owned(),
            FileIndex::Symbols {
                symbols: FileSymbols::new(path.to_owned(), vec![sym]).expect("file symbols"),
                refs: FileRefs::default(),
            },
        );
        if let Some(cause) = skipped {
            files.insert("src/slow.rs".to_owned(), FileIndex::Skipped(cause));
        }
        CommittedLinks::from_tree(TreeIndex {
            tree: id(tree_id),
            files,
            crates: CrateNames::new(),
            build_code: BuildCode::default(),
            other_files: 0,
            skipped: Skipped::default(),
        })
    }

    #[test]
    fn commit_lookup_reuses_cached_links_and_lazy_graph() {
        let cache = SharedTreeLinksCache::new(DEFAULT_LINKS_CACHE_BYTES);
        let commit = id(10);
        let entry = cache.insert(Some(commit), sample_links(11, "src/lib.rs", None));
        let first_graph = entry.graph();
        let hit = cache.get_by_commit(&commit).expect("cached");
        assert!(Arc::ptr_eq(&entry, &hit));
        assert!(Arc::ptr_eq(&first_graph, &hit.graph()));
    }

    #[test]
    fn a_tree_with_timed_out_blob_is_answered_but_not_cached() {
        let cache = SharedTreeLinksCache::default();
        let commit = id(10);
        let timed_out = sample_links(11, "src/lib.rs", Some(SkipCause::TimedOut));
        assert!(timed_out.retryable);
        assert_eq!(timed_out.unindexed, 1);

        let answer = cache.insert(Some(commit), timed_out);
        assert_eq!(answer.unindexed, 1);
        assert!(cache.get_by_commit(&commit).is_none());
        assert!(cache.get(&id(11)).is_none());

        let deterministic = sample_links(11, "src/lib.rs", Some(SkipCause::Crashed));
        assert!(!deterministic.retryable);
        assert_eq!(deterministic.unindexed, 1);
        let _ = cache.insert(Some(commit), deterministic);
        assert!(cache.get_by_commit(&commit).is_some());
    }

    #[test]
    fn debug_formatting_matches_type_alias_names() {
        assert_eq!(
            format!("{:?}", SharedTreeLinksCache::default()),
            "SharedTreeLinksCache"
        );
        assert_eq!(
            format!("{:?}", RepoTreeLinksCaches::default()),
            "RepoTreeLinksCaches"
        );
    }
}
