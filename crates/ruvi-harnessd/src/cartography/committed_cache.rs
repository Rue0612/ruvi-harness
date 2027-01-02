//! Generic bounded per-repository LRU cache stack for immutable committed tree
//! snapshots, keyed by tree [`ObjectId`].
//!
//! Also keeps a small bounded `commit -> tree` lookup map so repeated lookups
//! on an unchanged `HEAD` commit avoid `cat-file` round-trips while commits
//! sharing a tree still hit the tree cache.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use super::lru::{BoundedLru, lock_or_recover};
use crate::git_reader::ObjectId;

/// Maximum number of `commit -> tree` mappings retained per repository.
const MAX_COMMIT_TREE_ENTRIES: usize = 1024;

/// Metadata and accounting hooks for immutable committed-tree cache entries.
pub trait CommittedTreeEntry {
    /// Default byte budget per repository for this entry type.
    const DEFAULT_CAPACITY_BYTES: usize;
    /// Type name formatted by [`fmt::Debug`] for [`SharedCommittedTreeCache`].
    const SHARED_DEBUG_NAME: &'static str;
    /// Type name formatted by [`fmt::Debug`] for [`RepoCommittedTreeCaches`].
    const REPOS_DEBUG_NAME: &'static str;

    /// Tree [`ObjectId`] used as the primary cache key.
    fn tree_id(&self) -> ObjectId;

    /// Whether the entry had a non-deterministic skip and should be answered
    /// without being retained in the tree LRU.
    fn is_retryable(&self) -> bool;

    /// Estimated byte cost used for LRU eviction.
    fn byte_cost(&self) -> usize;
}

/// A byte-bounded least-recently-used cache of committed tree entries keyed by
/// tree [`ObjectId`].
pub struct CommittedTreeCache<T> {
    trees: BoundedLru<ObjectId, Arc<T>>,
    commits: BoundedLru<ObjectId, ObjectId>,
}

impl<T> CommittedTreeCache<T> {
    /// An empty cache holding at most about `capacity` bytes of entries.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            trees: BoundedLru::new(capacity),
            commits: BoundedLru::new(MAX_COMMIT_TREE_ENTRIES),
        }
    }

    /// The cached entry for `tree`, now the most recently used.
    pub fn get(&mut self, tree: &ObjectId) -> Option<Arc<T>> {
        self.trees.get(tree).map(Arc::clone)
    }

    /// Resolves `commit` through the cached `commit -> tree` map and returns
    /// its cached entry if both are present.
    pub fn get_by_commit(&mut self, commit: &ObjectId) -> Option<Arc<T>> {
        let tree = *self.commits.get(commit)?;
        self.get(&tree)
    }

    /// Records the immutable `commit -> tree` association, evicting the least
    /// recently used mapping when past the commit-map limit.
    pub fn record_commit_tree(&mut self, commit: ObjectId, tree: ObjectId) {
        self.commits.insert(commit, tree, 1);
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

impl<T: CommittedTreeEntry> CommittedTreeCache<T> {
    /// Stores `entry` for `entry.tree_id()` and evicts least-recently-used
    /// entries until the cache fits within `capacity`. A tree that may index
    /// better next time ([`CommittedTreeEntry::is_retryable`]) is answered but
    /// not kept.
    pub fn insert(&mut self, entry: T) -> Arc<T> {
        let tree = entry.tree_id();
        let entry = Arc::new(entry);
        if entry.is_retryable() {
            self.trees.remove(&tree);
            return entry;
        }
        let bytes = entry.byte_cost();
        self.trees.insert(tree, Arc::clone(&entry), bytes);
        entry
    }
}

/// Thread-safe [`CommittedTreeCache`] for one repository.
pub struct SharedCommittedTreeCache<T>(Arc<Mutex<CommittedTreeCache<T>>>);

impl<T> Clone for SharedCommittedTreeCache<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: CommittedTreeEntry> Default for SharedCommittedTreeCache<T> {
    fn default() -> Self {
        Self::new(T::DEFAULT_CAPACITY_BYTES)
    }
}

impl<T> SharedCommittedTreeCache<T> {
    /// An empty shared tree cache bounded by `capacity` bytes.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self(Arc::new(Mutex::new(CommittedTreeCache::new(capacity))))
    }

    /// Looks up a cached entry by tree [`ObjectId`].
    #[must_use]
    pub fn get(&self, tree: &ObjectId) -> Option<Arc<T>> {
        self.lock().get(tree)
    }

    /// Looks up a cached entry by commit [`ObjectId`].
    #[must_use]
    pub fn get_by_commit(&self, commit: &ObjectId) -> Option<Arc<T>> {
        self.lock().get_by_commit(commit)
    }

    /// Records a `commit -> tree` association.
    pub fn record_commit_tree(&self, commit: ObjectId, tree: ObjectId) {
        self.lock().record_commit_tree(commit, tree);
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

    fn lock(&self) -> MutexGuard<'_, CommittedTreeCache<T>> {
        lock_or_recover(&self.0)
    }
}

impl<T: CommittedTreeEntry> SharedCommittedTreeCache<T> {
    /// Inserts `entry` and optionally associates `commit` with
    /// `entry.tree_id()`.
    #[must_use]
    pub fn insert(&self, commit: Option<ObjectId>, entry: T) -> Arc<T> {
        let tree = entry.tree_id();
        let mut cache = self.lock();
        let stored = cache.insert(entry);
        if let Some(commit) = commit {
            cache.record_commit_tree(commit, tree);
        }
        stored
    }
}

impl<T: CommittedTreeEntry> fmt::Debug for SharedCommittedTreeCache<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(T::SHARED_DEBUG_NAME)
    }
}

/// Per-repository [`SharedCommittedTreeCache`] table, keyed by repository
/// objects directory.
pub struct RepoCommittedTreeCaches<T> {
    capacity_per_repo: usize,
    repos: Arc<Mutex<HashMap<PathBuf, SharedCommittedTreeCache<T>>>>,
}

impl<T> Clone for RepoCommittedTreeCaches<T> {
    fn clone(&self) -> Self {
        Self {
            capacity_per_repo: self.capacity_per_repo,
            repos: Arc::clone(&self.repos),
        }
    }
}

impl<T: CommittedTreeEntry> Default for RepoCommittedTreeCaches<T> {
    fn default() -> Self {
        Self::new(T::DEFAULT_CAPACITY_BYTES)
    }
}

impl<T> RepoCommittedTreeCaches<T> {
    /// Creates a table where each repository gets a `capacity_per_repo` byte
    /// LRU cache.
    #[must_use]
    pub fn new(capacity_per_repo: usize) -> Self {
        Self {
            capacity_per_repo,
            repos: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Returns the shared tree cache for `objects_dir`, creating it on first
    /// use.
    #[must_use]
    pub fn for_repo(&self, objects_dir: &Path) -> SharedCommittedTreeCache<T> {
        let mut repos = lock_or_recover(&self.repos);
        repos
            .entry(objects_dir.to_path_buf())
            .or_insert_with(|| SharedCommittedTreeCache::new(self.capacity_per_repo))
            .clone()
    }
}

impl<T: CommittedTreeEntry> fmt::Debug for RepoCommittedTreeCaches<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(T::REPOS_DEBUG_NAME)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CommittedTreeCache, CommittedTreeEntry, RepoCommittedTreeCaches, SharedCommittedTreeCache,
    };
    use crate::git_reader::ObjectId;

    const TEST_DEFAULT_BYTES: usize = 4096;

    #[derive(Clone, Debug)]
    struct TestEntry {
        tree: ObjectId,
        cost: usize,
        retryable: bool,
    }

    impl CommittedTreeEntry for TestEntry {
        const DEFAULT_CAPACITY_BYTES: usize = TEST_DEFAULT_BYTES;
        const SHARED_DEBUG_NAME: &'static str = "SharedTestCache";
        const REPOS_DEBUG_NAME: &'static str = "RepoTestCaches";

        fn tree_id(&self) -> ObjectId {
            self.tree
        }

        fn is_retryable(&self) -> bool {
            self.retryable
        }

        fn byte_cost(&self) -> usize {
            self.cost
        }
    }

    fn id(n: u8) -> ObjectId {
        ObjectId::parse(&format!("{n:02x}").repeat(20)).expect("oid")
    }

    fn sample_entry(tree_id: u8, cost: usize, retryable: bool) -> TestEntry {
        TestEntry {
            tree: id(tree_id),
            cost,
            retryable,
        }
    }

    #[test]
    fn evicts_least_recently_used_tree_within_byte_budget() {
        let t1 = sample_entry(1, 100, false);
        let t2 = sample_entry(2, 100, false);
        let t3 = sample_entry(3, 100, false);
        let budget = t1.byte_cost() + t2.byte_cost();
        let mut cache = CommittedTreeCache::new(budget);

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
        let cache = SharedCommittedTreeCache::new(TEST_DEFAULT_BYTES);
        let commit = id(10);
        let _ = cache.insert(Some(commit), sample_entry(11, 100, false));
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
        let cache = SharedCommittedTreeCache::<TestEntry>::default();
        let commit = id(10);
        let mut entry = sample_entry(11, 100, true);
        let answer = cache.insert(Some(commit), entry.clone());
        assert!(answer.retryable);
        assert!(cache.get_by_commit(&commit).is_none());
        assert!(cache.get(&id(11)).is_none());

        entry.retryable = false;
        let _ = cache.insert(Some(commit), entry);
        assert!(cache.get_by_commit(&commit).is_some());
    }

    #[test]
    fn per_repo_caches_are_isolated() {
        let repos = RepoCommittedTreeCaches::<TestEntry>::default();
        let a = repos.for_repo(std::path::Path::new("/repo-a/.git/objects"));
        let b = repos.for_repo(std::path::Path::new("/repo-b/.git/objects"));
        let _ = a.insert(None, sample_entry(1, 100, false));
        assert_eq!(a.len(), 1);
        assert!(b.is_empty());
    }
}
