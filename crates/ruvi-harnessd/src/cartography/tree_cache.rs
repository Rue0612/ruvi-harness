//! Bounded per-repository LRU cache of immutable committed tree symbol maps
//! (`TreeSymbols`), keyed by tree [`ObjectId`].
//!
//! Also keeps a small bounded `commit -> tree` lookup map so paginated
//! `repo_map` calls on an unchanged `HEAD` commit avoid even `cat-file`
//! round-trips while commits sharing a tree still hit the tree cache.

use std::collections::HashMap;
use std::fmt;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use collective::cartography::symbol::FileSymbols;

use super::lru::{BoundedLru, ENTRY_OVERHEAD_BYTES, lock_or_recover, symbol_record_cost};
use super::tree::TreeSymbols;
use crate::git_reader::ObjectId;

/// Default byte budget per repository for cached committed tree symbol maps.
pub const DEFAULT_TREE_CACHE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum number of `commit -> tree` mappings retained per repository.
const MAX_COMMIT_TREE_ENTRIES: usize = 1024;

/// A byte-bounded least-recently-used cache of committed [`TreeSymbols`]
/// keyed by tree [`ObjectId`].
pub struct TreeSymbolCache {
    trees: BoundedLru<ObjectId, Arc<TreeSymbols>>,
    commits: BoundedLru<ObjectId, ObjectId>,
}

impl TreeSymbolCache {
    /// An empty cache holding at most about `capacity` bytes of tree maps.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            trees: BoundedLru::new(capacity),
            commits: BoundedLru::new(MAX_COMMIT_TREE_ENTRIES),
        }
    }

    /// The cached symbol map for `tree`, now the most recently used.
    pub fn get(&mut self, tree: &ObjectId) -> Option<Arc<TreeSymbols>> {
        self.trees.get(tree).map(Arc::clone)
    }

    /// Resolves `commit` through the cached `commit -> tree` map and returns
    /// its cached [`TreeSymbols`] if both are present.
    pub fn get_by_commit(&mut self, commit: &ObjectId) -> Option<Arc<TreeSymbols>> {
        let tree = *self.commits.get(commit)?;
        self.get(&tree)
    }

    /// Records the immutable `commit -> tree` association, evicting the least
    /// recently used mapping when past the commit-map limit.
    pub fn record_commit_tree(&mut self, commit: ObjectId, tree: ObjectId) {
        self.commits.insert(commit, tree, 1);
    }

    /// Stores `symbols` for `symbols.tree` and evicts least-recently-used
    /// entries until the cache fits within `capacity`. A tree that may index
    /// better next time ([`TreeSymbols::retryable`]) is answered but not kept.
    pub fn insert(&mut self, symbols: TreeSymbols) -> Arc<TreeSymbols> {
        let tree = symbols.tree;
        let symbols = Arc::new(symbols);
        if symbols.retryable {
            self.trees.remove(&tree);
            return symbols;
        }
        let bytes = tree_cost(&symbols);
        self.trees.insert(tree, Arc::clone(&symbols), bytes);
        symbols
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

    /// Estimated bytes held.
    #[must_use]
    pub const fn used_bytes(&self) -> usize {
        self.trees.used()
    }
}

fn tree_cost(tree: &TreeSymbols) -> usize {
    let files: usize = tree
        .files
        .iter()
        .map(|(path, file)| {
            size_of::<String>() + path.len() + size_of::<FileSymbols>() + file_symbols_cost(file)
        })
        .sum();
    let skipped: usize = tree
        .skipped
        .iter()
        .map(|path| size_of::<String>() + path.len())
        .sum();
    ENTRY_OVERHEAD_BYTES + files + skipped
}

fn file_symbols_cost(file: &FileSymbols) -> usize {
    let symbols: usize = file.symbols().iter().map(symbol_record_cost).sum();
    file.path().len() + symbols
}

/// Thread-safe [`TreeSymbolCache`] for one repository.
#[derive(Clone)]
pub struct SharedTreeSymbolCache(Arc<Mutex<TreeSymbolCache>>);

impl Default for SharedTreeSymbolCache {
    fn default() -> Self {
        Self::new(DEFAULT_TREE_CACHE_BYTES)
    }
}

impl SharedTreeSymbolCache {
    /// An empty shared tree cache bounded by `capacity` bytes.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self(Arc::new(Mutex::new(TreeSymbolCache::new(capacity))))
    }

    /// Looks up cached tree symbols by tree [`ObjectId`].
    #[must_use]
    pub fn get(&self, tree: &ObjectId) -> Option<Arc<TreeSymbols>> {
        self.lock().get(tree)
    }

    /// Looks up cached tree symbols by commit [`ObjectId`].
    #[must_use]
    pub fn get_by_commit(&self, commit: &ObjectId) -> Option<Arc<TreeSymbols>> {
        self.lock().get_by_commit(commit)
    }

    /// Records a `commit -> tree` association.
    pub fn record_commit_tree(&self, commit: ObjectId, tree: ObjectId) {
        self.lock().record_commit_tree(commit, tree);
    }

    /// Inserts `symbols` and optionally associates `commit` with `symbols.tree`.
    #[must_use]
    pub fn insert(&self, commit: Option<ObjectId>, symbols: TreeSymbols) -> Arc<TreeSymbols> {
        let tree = symbols.tree;
        let mut cache = self.lock();
        let stored = cache.insert(symbols);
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

    fn lock(&self) -> MutexGuard<'_, TreeSymbolCache> {
        lock_or_recover(&self.0)
    }
}

impl fmt::Debug for SharedTreeSymbolCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedTreeSymbolCache")
    }
}

/// Per-repository [`SharedTreeSymbolCache`] table, keyed by repository
/// objects directory.
#[derive(Clone)]
pub struct RepoTreeSymbolCaches {
    capacity_per_repo: usize,
    repos: Arc<Mutex<HashMap<PathBuf, SharedTreeSymbolCache>>>,
}

impl Default for RepoTreeSymbolCaches {
    fn default() -> Self {
        Self::new(DEFAULT_TREE_CACHE_BYTES)
    }
}

impl RepoTreeSymbolCaches {
    /// Creates a table where each repository gets a `capacity_per_repo` byte
    /// LRU cache.
    #[must_use]
    pub fn new(capacity_per_repo: usize) -> Self {
        Self {
            capacity_per_repo,
            repos: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Returns the shared tree cache for `objects_dir`, creating it on first use.
    #[must_use]
    pub fn for_repo(&self, objects_dir: &Path) -> SharedTreeSymbolCache {
        let mut repos = lock_or_recover(&self.repos);
        repos
            .entry(objects_dir.to_path_buf())
            .or_insert_with(|| SharedTreeSymbolCache::new(self.capacity_per_repo))
            .clone()
    }
}

impl fmt::Debug for RepoTreeSymbolCaches {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RepoTreeSymbolCaches")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
    use collective::memory::anchor::TaggedHash;

    use super::{
        DEFAULT_TREE_CACHE_BYTES, RepoTreeSymbolCaches, SharedTreeSymbolCache, TreeSymbolCache,
        TreeSymbols, tree_cost,
    };
    use crate::git_reader::ObjectId;

    const HASH: &str =
        "sha256-ast1:3333333333333333333333333333333333333333333333333333333333333333";

    fn id(n: u8) -> ObjectId {
        ObjectId::parse(&format!("{n:02x}").repeat(20)).expect("oid")
    }

    fn sample_tree(tree_id: u8, path: &str) -> TreeSymbols {
        let sym = SymbolRecord {
            qualname: "f".to_owned(),
            kind: SymbolKind::Fn,
            hash: TaggedHash::parse(HASH).expect("hash"),
            lines: LineSpan { start: 1, end: 2 },
        };
        let mut files = BTreeMap::new();
        files.insert(
            path.to_owned(),
            FileSymbols::new(path.to_owned(), vec![sym]).expect("file symbols"),
        );
        TreeSymbols {
            tree: id(tree_id),
            files,
            skipped: BTreeSet::new(),
            retryable: false,
        }
    }

    #[test]
    fn evicts_least_recently_used_tree_within_byte_budget() {
        let t1 = sample_tree(1, "src/a.rs");
        let t2 = sample_tree(2, "src/b.rs");
        let t3 = sample_tree(3, "src/c.rs");
        let budget = tree_cost(&t1) + tree_cost(&t2);
        let mut cache = TreeSymbolCache::new(budget);

        let _ = cache.insert(t1);
        let _ = cache.insert(t2);
        // Touch tree 1 so tree 2 becomes least recently used.
        assert!(cache.get(&id(1)).is_some());
        let _ = cache.insert(t3);

        assert_eq!(cache.len(), 2);
        assert!(cache.used_bytes() <= budget);
        assert!(cache.get(&id(1)).is_some());
        assert!(cache.get(&id(2)).is_none());
        assert!(cache.get(&id(3)).is_some());
    }

    #[test]
    fn commit_lookup_reuses_cached_tree_and_recovers_from_poison() {
        let cache = SharedTreeSymbolCache::new(DEFAULT_TREE_CACHE_BYTES);
        let commit = id(10);
        let tree = sample_tree(11, "src/lib.rs");
        let _ = cache.insert(Some(commit), tree);
        assert!(cache.get_by_commit(&commit).is_some());

        let poisoned = cache.clone();
        let handle = std::thread::spawn(move || {
            let _guard = poisoned.0.lock().expect("lock");
            panic!("simulated panic");
        });
        assert!(handle.join().is_err());

        assert_eq!(cache.len(), 1);
        assert!(cache.get_by_commit(&commit).is_some());
    }

    /// A missed deadline may depend on load, so the tree is indexed again
    /// instead of missing that file for as long as the cache lives.
    #[test]
    fn a_tree_worth_retrying_is_not_kept() {
        let cache = SharedTreeSymbolCache::default();
        let commit = id(10);
        let mut tree = sample_tree(11, "src/lib.rs");
        tree.skipped.insert("src/slow.rs".to_owned());
        tree.retryable = true;
        let answer = cache.insert(Some(commit), tree.clone());
        assert!(answer.skipped.contains("src/slow.rs"));
        assert!(cache.get_by_commit(&commit).is_none());

        tree.retryable = false;
        let _ = cache.insert(Some(commit), tree);
        assert!(cache.get_by_commit(&commit).is_some());
    }

    #[test]
    fn per_repo_caches_are_isolated() {
        let repos = RepoTreeSymbolCaches::default();
        let a = repos.for_repo(std::path::Path::new("/repo-a/.git/objects"));
        let b = repos.for_repo(std::path::Path::new("/repo-b/.git/objects"));
        let _ = a.insert(None, sample_tree(1, "src/a.rs"));
        assert_eq!(a.len(), 1);
        assert!(b.is_empty());
    }
}
