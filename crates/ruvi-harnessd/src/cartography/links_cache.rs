//! Bounded per-repository LRU cache of immutable committed tree link snapshots
//! (`CommittedLinks`), keyed by tree [`ObjectId`].
//!
//! Each entry stores the committed [`TreeIndex`], its precomputed `unindexed`
//! count, whether any blob had a retryable skip, and a lazily initialized
//! [`SymbolGraph`] so repeated `find_uses` calls on a clean worktree return the
//! cached `Arc<SymbolGraph>` directly without re-listing the tree, re-reading
//! manifests, or rebuilding the graph.

use std::collections::HashMap;
use std::fmt;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use collective::cartography::graph::{Edge, NodeId, SymbolGraph};
use collective::cartography::symbol::FileSymbols;

use super::lru::{
    BoundedLru, ENTRY_OVERHEAD_BYTES, file_refs_cost, lock_or_recover, symbol_record_cost,
};
use super::tree::{FileIndex, TreeIndex};
use crate::git_reader::ObjectId;

/// Default byte budget per repository for cached committed tree links and their
/// lazily resolved symbol graphs.
pub const DEFAULT_LINKS_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum number of `commit -> tree` mappings retained per repository.
const MAX_COMMIT_TREE_ENTRIES: usize = 1024;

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

/// A byte-bounded least-recently-used cache of [`CommittedLinks`] keyed by
/// tree [`ObjectId`].
pub struct TreeLinksCache {
    trees: BoundedLru<ObjectId, Arc<CommittedLinks>>,
    commits: BoundedLru<ObjectId, ObjectId>,
}

impl TreeLinksCache {
    /// An empty cache holding at most about `capacity` bytes of tree links and
    /// their realized symbol graphs.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            trees: BoundedLru::new(capacity),
            commits: BoundedLru::new(MAX_COMMIT_TREE_ENTRIES),
        }
    }

    /// The cached links for `tree`, now the most recently used.
    pub fn get(&mut self, tree: &ObjectId) -> Option<Arc<CommittedLinks>> {
        self.trees.get(tree).map(Arc::clone)
    }

    /// Resolves `commit` through the cached `commit -> tree` map and returns
    /// its cached [`CommittedLinks`] if both are present.
    pub fn get_by_commit(&mut self, commit: &ObjectId) -> Option<Arc<CommittedLinks>> {
        let tree = *self.commits.get(commit)?;
        self.get(&tree)
    }

    /// Records the immutable `commit -> tree` association, evicting the least
    /// recently used mapping when past the commit-map limit.
    pub fn record_commit_tree(&mut self, commit: ObjectId, tree: ObjectId) {
        self.commits.insert(commit, tree, 1);
    }

    /// Stores `links` for `links.index.tree` and evicts least-recently-used
    /// entries until the cache fits within `capacity`. A tree that may index
    /// better next time ([`CommittedLinks::retryable`]) is answered but not
    /// kept.
    pub fn insert(&mut self, links: CommittedLinks) -> Arc<CommittedLinks> {
        let tree = links.index.tree;
        let links = Arc::new(links);
        if links.retryable {
            self.trees.remove(&tree);
            return links;
        }
        let bytes = links_cost(&links);
        self.trees.insert(tree, Arc::clone(&links), bytes);
        links
    }

    /// Number of cached trees.
    #[must_use]
    pub fn len(&self) -> usize {
        self.trees.len()
    }

    /// Whether no trees are cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.trees.is_empty()
    }

    /// Estimated bytes held (including a reserve for realized symbol graphs).
    #[must_use]
    pub const fn used_bytes(&self) -> usize {
        self.trees.used()
    }
}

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

fn file_symbols_cost(file: &FileSymbols) -> usize {
    let symbols: usize = file.symbols().iter().map(symbol_record_cost).sum();
    size_of::<FileSymbols>() + file.path().len() + symbols
}

/// Thread-safe [`TreeLinksCache`] for one repository.
#[derive(Clone)]
pub struct SharedTreeLinksCache(Arc<Mutex<TreeLinksCache>>);

impl Default for SharedTreeLinksCache {
    fn default() -> Self {
        Self::new(DEFAULT_LINKS_CACHE_BYTES)
    }
}

impl SharedTreeLinksCache {
    /// An empty shared links cache bounded by `capacity` bytes.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self(Arc::new(Mutex::new(TreeLinksCache::new(capacity))))
    }

    /// Looks up cached tree links by tree [`ObjectId`].
    #[must_use]
    pub fn get(&self, tree: &ObjectId) -> Option<Arc<CommittedLinks>> {
        self.lock().get(tree)
    }

    /// Looks up cached tree links by commit [`ObjectId`].
    #[must_use]
    pub fn get_by_commit(&self, commit: &ObjectId) -> Option<Arc<CommittedLinks>> {
        self.lock().get_by_commit(commit)
    }

    /// Records a `commit -> tree` association.
    pub fn record_commit_tree(&self, commit: ObjectId, tree: ObjectId) {
        self.lock().record_commit_tree(commit, tree);
    }

    /// Inserts `links` and optionally associates `commit` with
    /// `links.index.tree`.
    #[must_use]
    pub fn insert(&self, commit: Option<ObjectId>, links: CommittedLinks) -> Arc<CommittedLinks> {
        let tree = links.index.tree;
        let mut cache = self.lock();
        let stored = cache.insert(links);
        if let Some(commit) = commit {
            cache.record_commit_tree(commit, tree);
        }
        stored
    }

    /// Number of cached trees.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Whether no trees are cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    /// Estimated bytes held.
    #[must_use]
    pub fn used_bytes(&self) -> usize {
        self.lock().used_bytes()
    }

    fn lock(&self) -> MutexGuard<'_, TreeLinksCache> {
        lock_or_recover(&self.0)
    }
}

impl fmt::Debug for SharedTreeLinksCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedTreeLinksCache")
    }
}

/// Per-repository [`SharedTreeLinksCache`] table, keyed by repository objects
/// directory.
#[derive(Clone)]
pub struct RepoTreeLinksCaches {
    capacity_per_repo: usize,
    repos: Arc<Mutex<HashMap<PathBuf, SharedTreeLinksCache>>>,
}

impl Default for RepoTreeLinksCaches {
    fn default() -> Self {
        Self::new(DEFAULT_LINKS_CACHE_BYTES)
    }
}

impl RepoTreeLinksCaches {
    /// Creates a table where each repository gets a `capacity_per_repo` byte
    /// LRU cache.
    #[must_use]
    pub fn new(capacity_per_repo: usize) -> Self {
        Self {
            capacity_per_repo,
            repos: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Returns the shared links cache for `objects_dir`, creating it on first
    /// use.
    #[must_use]
    pub fn for_repo(&self, objects_dir: &Path) -> SharedTreeLinksCache {
        let mut repos = lock_or_recover(&self.repos);
        repos
            .entry(objects_dir.to_path_buf())
            .or_insert_with(|| SharedTreeLinksCache::new(self.capacity_per_repo))
            .clone()
    }
}

impl fmt::Debug for RepoTreeLinksCaches {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RepoTreeLinksCaches")
    }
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
        TreeLinksCache, links_cost,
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
    fn evicts_least_recently_used_tree_within_byte_budget() {
        let t1 = sample_links(1, "src/a.rs", None);
        let t2 = sample_links(2, "src/b.rs", None);
        let t3 = sample_links(3, "src/c.rs", None);
        let budget = links_cost(&t1) + links_cost(&t2);
        let mut cache = TreeLinksCache::new(budget);

        let _ = cache.insert(t1);
        let _ = cache.insert(t2);
        assert!(cache.get(&id(1)).is_some());
        let _ = cache.insert(t3);

        assert_eq!(cache.len(), 2);
        assert!(cache.used_bytes() <= budget);
        assert!(cache.get(&id(1)).is_some());
        assert!(cache.get(&id(2)).is_none());
        assert!(cache.get(&id(3)).is_some());
    }

    #[test]
    fn commit_lookup_reuses_cached_links_and_graph_and_recovers_from_poison() {
        let cache = SharedTreeLinksCache::new(DEFAULT_LINKS_CACHE_BYTES);
        let commit = id(10);
        let entry = cache.insert(Some(commit), sample_links(11, "src/lib.rs", None));
        let first_graph = entry.graph();
        let hit = cache.get_by_commit(&commit).expect("cached");
        assert!(Arc::ptr_eq(&entry, &hit));
        assert!(Arc::ptr_eq(&first_graph, &hit.graph()));

        let poisoned = cache.clone();
        let handle = std::thread::spawn(move || {
            let _guard = poisoned.0.lock().expect("lock");
            panic!("simulated panic");
        });
        assert!(handle.join().is_err());

        assert_eq!(cache.len(), 1);
        assert!(cache.get_by_commit(&commit).is_some());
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
    fn per_repo_caches_are_isolated() {
        let repos = RepoTreeLinksCaches::default();
        let a = repos.for_repo(std::path::Path::new("/repo-a/.git/objects"));
        let b = repos.for_repo(std::path::Path::new("/repo-b/.git/objects"));
        let _ = a.insert(None, sample_links(1, "src/a.rs", None));
        assert_eq!(a.len(), 1);
        assert!(b.is_empty());
    }
}
