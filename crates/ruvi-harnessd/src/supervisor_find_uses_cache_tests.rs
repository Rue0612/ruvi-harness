//! Regression tests for committed tree link caching and dirty worktree
//! `find_uses` graph memoization.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use collective::cartography::refs::{FileRefs, RefKind, SymbolRef};
use collective::cartography::symbol::{LineSpan, SymbolKind, SymbolRecord};
use collective::memory::anchor::TaggedHash;
use collective::verify::status::{Change, WorktreeStatus};

use super::{CachedWorktreeUses, DirtyUsesKey, resolve_committed_links, worktree_uses};
use crate::agent_find_uses::ProjectUses;
use crate::cartography::{
    BlobIndex, BlobKey, CommittedLinks, DEFAULT_CACHE_BYTES, DEFAULT_LINKS_CACHE_BYTES,
    RepoTreeLinksCaches, SharedBlobCache, SkipCause, TreeReader, TreeSymbols, index_tree_with,
    lock_or_recover,
};
use crate::git_reader::{
    BlobRead, GitReadError, ObjectId, ReaderPool, Skipped, TreeFile, TreeListing,
};
use crate::supervisor_surgical_map::MapBackend;

const HASH: &str = "sha256-ast1:4444444444444444444444444444444444444444444444444444444444444444";

fn oid(n: u8) -> ObjectId {
    ObjectId::parse(&format!("{n:02x}").repeat(20)).expect("oid")
}

fn indexed(text: &str) -> BlobIndex {
    if text == "TIMEOUT" {
        return BlobIndex::Skipped(SkipCause::TimedOut);
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let (name, refs) = match words.as_slice() {
        [name] => (*name, Vec::new()),
        [name, "calls", other] => {
            let call = SymbolRef {
                from: 0,
                kind: RefKind::Calls,
                path: vec![(*other).to_owned()],
                on: None,
            };
            (*name, vec![call])
        }
        _ => return BlobIndex::Skipped(SkipCause::Crashed),
    };
    BlobIndex::Symbols {
        symbols: vec![SymbolRecord {
            qualname: name.to_owned(),
            kind: SymbolKind::Fn,
            hash: TaggedHash::parse(HASH).unwrap(),
            lines: LineSpan { start: 1, end: 3 },
        }],
        refs: FileRefs {
            refs,
            imports: Vec::new(),
            written: Vec::new(),
        },
    }
}

#[derive(Default)]
struct CacheCounters {
    tree_of_calls: AtomicUsize,
    ls_tree_calls: AtomicUsize,
    manifest_reads: AtomicUsize,
    dirty_index_calls: AtomicUsize,
}

struct FakeGitReader {
    commit_trees: HashMap<ObjectId, ObjectId>,
    trees: HashMap<ObjectId, Vec<TreeFile>>,
    blobs: HashMap<ObjectId, BlobRead>,
    counters: Arc<CacheCounters>,
}

impl FakeGitReader {
    fn tree_of(&self, commit: ObjectId) -> Result<ObjectId, GitReadError> {
        self.counters.tree_of_calls.fetch_add(1, Ordering::SeqCst);
        self.commit_trees
            .get(&commit)
            .copied()
            .ok_or(GitReadError::NotFound {
                id: commit,
                expected: "commit",
            })
    }
}

impl TreeReader for FakeGitReader {
    fn list_tree(&mut self, tree: ObjectId) -> Result<TreeListing, GitReadError> {
        self.counters.ls_tree_calls.fetch_add(1, Ordering::SeqCst);
        let files = self
            .trees
            .get(&tree)
            .cloned()
            .ok_or(GitReadError::NotFound {
                id: tree,
                expected: "tree",
            })?;
        Ok(TreeListing {
            files,
            skipped: Skipped::default(),
        })
    }

    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        if let Some(BlobRead::Bytes(bytes)) = self.blobs.get(&blob)
            && bytes.starts_with(b"[package]")
        {
            self.counters.manifest_reads.fetch_add(1, Ordering::SeqCst);
        }
        self.blobs
            .get(&blob)
            .cloned()
            .ok_or(GitReadError::NotFound {
                id: blob,
                expected: "blob",
            })
    }
}

struct CachedHarness {
    repo_dir: PathBuf,
    blobs_cache: SharedBlobCache,
    links_caches: RepoTreeLinksCaches,
    readers: ReaderPool<FakeGitReader>,
    commit_trees: Mutex<HashMap<ObjectId, ObjectId>>,
    trees: Mutex<HashMap<ObjectId, Vec<TreeFile>>>,
    blobs: Mutex<HashMap<ObjectId, BlobRead>>,
    status: Mutex<WorktreeStatus>,
    dirty_files: Mutex<HashMap<String, Result<String, String>>>,
    dirty_uses: Arc<Mutex<Option<CachedWorktreeUses>>>,
    counters: Arc<CacheCounters>,
}

impl std::fmt::Debug for CachedHarness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CachedHarness")
    }
}

impl CachedHarness {
    fn new() -> Self {
        Self {
            repo_dir: PathBuf::from("/fake/repo/.git/objects"),
            blobs_cache: SharedBlobCache::new(DEFAULT_CACHE_BYTES),
            links_caches: RepoTreeLinksCaches::new(DEFAULT_LINKS_CACHE_BYTES),
            readers: ReaderPool::default(),
            commit_trees: Mutex::new(HashMap::new()),
            trees: Mutex::new(HashMap::new()),
            blobs: Mutex::new(HashMap::new()),
            status: Mutex::new(WorktreeStatus::default()),
            dirty_files: Mutex::new(HashMap::new()),
            dirty_uses: Arc::new(Mutex::new(None)),
            counters: Arc::new(CacheCounters::default()),
        }
    }

    fn seed_blob(&self, blob: ObjectId, text: &str) {
        let _ = self
            .blobs_cache
            .insert_batch(vec![(BlobKey::current(blob), indexed(text))]);
    }

    fn seed_manifest(&self, blob: ObjectId, name: &str) {
        self.blobs.lock().unwrap().insert(
            blob,
            BlobRead::Bytes(format!("[package]\nname = \"{name}\"\n").into_bytes()),
        );
    }

    fn add_commit(&self, commit: ObjectId, tree: ObjectId, files: Vec<(&str, ObjectId)>) {
        self.commit_trees.lock().unwrap().insert(commit, tree);
        let entries = files
            .into_iter()
            .map(|(path, blob)| TreeFile {
                path: path.to_owned(),
                blob,
                executable: false,
            })
            .collect();
        self.trees.lock().unwrap().insert(tree, entries);
    }

    fn set_status(&self, head: Option<ObjectId>, changes: Vec<(&str, bool)>) {
        *self.status.lock().unwrap() = WorktreeStatus {
            head: head.map(|id| id.to_string()),
            changes: changes
                .into_iter()
                .map(|(path, deleted)| Change {
                    path: path.to_owned(),
                    deleted,
                })
                .collect(),
            ..WorktreeStatus::default()
        };
    }

    fn set_dirty(&self, path: &str, content: Result<&str, &str>) {
        self.dirty_files.lock().unwrap().insert(
            path.to_owned(),
            content.map(str::to_owned).map_err(str::to_owned),
        );
    }
}

impl MapBackend for CachedHarness {
    fn status(&self) -> Result<WorktreeStatus, String> {
        Ok(self.status.lock().unwrap().clone())
    }

    fn committed(&self, _head: &str) -> Result<Arc<TreeSymbols>, String> {
        unreachable!("find_uses uses committed_links")
    }

    fn committed_links(&self, head: &str) -> Result<Arc<CommittedLinks>, String> {
        let commit = ObjectId::parse(head).map_err(|err| err.to_string())?;
        let cache = self.links_caches.for_repo(&self.repo_dir);
        resolve_committed_links(
            &cache,
            commit,
            || {
                self.readers.reader(&self.repo_dir, || {
                    Ok(FakeGitReader {
                        commit_trees: self.commit_trees.lock().unwrap().clone(),
                        trees: self.trees.lock().unwrap().clone(),
                        blobs: self.blobs.lock().unwrap().clone(),
                        counters: Arc::clone(&self.counters),
                    })
                })
            },
            |reader, commit| {
                reader
                    .request(|reader| reader.tree_of(commit))
                    .map_err(|err| err.to_string())
            },
            |reader, tree| {
                let launch = || -> Command { panic!("unexpected helper spawn") };
                index_tree_with(
                    reader,
                    &self.blobs_cache,
                    &launch,
                    Duration::from_secs(1),
                    tree,
                )
                .map_err(|err| err.to_string())
            },
        )
    }

    fn read_dirty(&self, paths: &[&str]) -> Vec<Result<(String, String), String>> {
        let dirty = self.dirty_files.lock().unwrap();
        paths
            .iter()
            .map(|&path| {
                dirty
                    .get(path)
                    .cloned()
                    .unwrap_or_else(|| Err(format!("missing dirty file {path}")))
                    .map(|text| (path.to_owned(), text))
            })
            .collect()
    }

    fn index_dirty(&self, blobs: &[&[u8]]) -> Result<Vec<BlobIndex>, String> {
        self.counters
            .dirty_index_calls
            .fetch_add(1, Ordering::SeqCst);
        Ok(blobs
            .iter()
            .map(|blob| indexed(std::str::from_utf8(blob).unwrap()))
            .collect())
    }

    fn cached_dirty_uses(&self, key: &DirtyUsesKey) -> Option<ProjectUses> {
        let guard = lock_or_recover(&self.dirty_uses);
        guard.as_ref().and_then(|cached| cached.get(key))
    }

    fn store_dirty_uses(&self, key: DirtyUsesKey, uses: ProjectUses) {
        let mut guard = lock_or_recover(&self.dirty_uses);
        *guard = Some(CachedWorktreeUses::new(key, uses));
    }
}

fn seeded_harness() -> (CachedHarness, ObjectId, ObjectId) {
    let harness = CachedHarness::new();
    let commit = oid(1);
    let tree = oid(10);
    harness.seed_manifest(oid(20), "demo");
    harness.seed_blob(oid(21), "run calls save");
    harness.seed_blob(oid(22), "save");
    harness.add_commit(
        commit,
        tree,
        vec![
            ("Cargo.toml", oid(20)),
            ("src/a.rs", oid(21)),
            ("src/store.rs", oid(22)),
        ],
    );
    harness.set_status(Some(commit), Vec::new());
    (harness, commit, tree)
}

#[test]
fn links_at_hits_commit_and_tree_caches_and_clean_worktree_reuses_graph() {
    let (harness, commit, tree) = seeded_harness();
    let commit2 = oid(2);
    harness.commit_trees.lock().unwrap().insert(commit2, tree);

    let first = worktree_uses(&harness).unwrap();
    let second = worktree_uses(&harness).unwrap();
    assert!(Arc::ptr_eq(&first.graph, &second.graph));
    assert_eq!(harness.counters.tree_of_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.counters.ls_tree_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.counters.manifest_reads.load(Ordering::SeqCst), 1);

    // A non-Rust change still uses the cached committed graph directly.
    harness.set_status(Some(commit), vec![("README.md", false)]);
    let non_rust = worktree_uses(&harness).unwrap();
    assert!(Arc::ptr_eq(&first.graph, &non_rust.graph));
    assert_eq!(harness.counters.dirty_index_calls.load(Ordering::SeqCst), 0);

    // A second commit pointing to the same tree resolves tree_of once, then
    // hits the tree cache without re-listing or re-reading manifests.
    harness.set_status(Some(commit2), Vec::new());
    let third = worktree_uses(&harness).unwrap();
    assert!(Arc::ptr_eq(&first.graph, &third.graph));
    assert_eq!(harness.counters.tree_of_calls.load(Ordering::SeqCst), 2);
    assert_eq!(harness.counters.ls_tree_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.counters.manifest_reads.load(Ordering::SeqCst), 1);
}

#[test]
fn dirty_worktree_caches_unchanged_edits_and_invalidates_on_change() {
    let (harness, commit, _) = seeded_harness();
    harness.set_status(Some(commit), vec![("src/a.rs", false)]);
    harness.set_dirty("src/a.rs", Ok("edited calls save"));

    let first = worktree_uses(&harness).unwrap();
    let second = worktree_uses(&harness).unwrap();
    assert!(Arc::ptr_eq(&first.graph, &second.graph));
    assert_eq!(harness.counters.dirty_index_calls.load(Ordering::SeqCst), 1);

    // Editing the dirty file invalidates the dirty cache and updates callers.
    harness.set_dirty("src/a.rs", Ok("other calls save"));
    let edited = worktree_uses(&harness).unwrap();
    assert!(!Arc::ptr_eq(&first.graph, &edited.graph));
    assert_eq!(harness.counters.dirty_index_calls.load(Ordering::SeqCst), 2);

    // Adding a new dirty file invalidates the cache.
    harness.set_status(
        Some(commit),
        vec![("src/a.rs", false), ("src/extra.rs", false)],
    );
    harness.set_dirty("src/extra.rs", Ok("extra calls save"));
    let added = worktree_uses(&harness).unwrap();
    assert!(!Arc::ptr_eq(&edited.graph, &added.graph));
    assert_eq!(harness.counters.dirty_index_calls.load(Ordering::SeqCst), 3);

    // Deleting a dirty file invalidates the cache.
    harness.set_status(Some(commit), vec![("src/a.rs", true)]);
    let deleted = worktree_uses(&harness).unwrap();
    assert!(!Arc::ptr_eq(&added.graph, &deleted.graph));
    let deleted_repeat = worktree_uses(&harness).unwrap();
    assert!(Arc::ptr_eq(&deleted.graph, &deleted_repeat.graph));
}

#[test]
fn unreadable_and_timed_out_dirty_files_are_not_cached() {
    let (harness, commit, _) = seeded_harness();

    // Unreadable dirty file is counted as unindexed and not cached.
    harness.set_status(Some(commit), vec![("src/a.rs", false)]);
    harness.set_dirty("src/a.rs", Err("permission denied"));
    let unreadable = worktree_uses(&harness).unwrap();
    assert_eq!(unreadable.unindexed, 1);
    assert!(harness.dirty_uses.lock().unwrap().is_none());

    // Timed-out dirty file is counted as unindexed and not cached.
    harness.set_dirty("src/a.rs", Ok("TIMEOUT"));
    let timed_out = worktree_uses(&harness).unwrap();
    assert_eq!(timed_out.unindexed, 1);
    assert!(harness.dirty_uses.lock().unwrap().is_none());
    let _ = worktree_uses(&harness).unwrap();
    assert_eq!(harness.counters.dirty_index_calls.load(Ordering::SeqCst), 2);
}

#[test]
fn committed_tree_with_timed_out_blob_is_not_cached() {
    let harness = CachedHarness::new();
    let commit = oid(3);
    let tree = oid(30);
    harness.seed_blob(oid(31), "save");
    harness.seed_blob(oid(32), "TIMEOUT");
    harness.add_commit(
        commit,
        tree,
        vec![("src/store.rs", oid(31)), ("src/slow.rs", oid(32))],
    );
    harness.set_status(Some(commit), Vec::new());

    let first = worktree_uses(&harness).unwrap();
    assert_eq!(first.unindexed, 1);
    assert!(
        harness
            .links_caches
            .for_repo(&harness.repo_dir)
            .get_by_commit(&commit)
            .is_none()
    );
    let _ = worktree_uses(&harness).unwrap();
    assert_eq!(harness.counters.ls_tree_calls.load(Ordering::SeqCst), 2);
}
