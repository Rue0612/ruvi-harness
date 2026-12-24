//! Regression and unit tests for [`WorktreeMap`] caching, shared reader reuse,
//! `BTreeMap::range` slicing, query-scoped dirty-file reads, and exact
//! `unindexed` tracking.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use collective::cartography::refs::FileRefs;
use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use collective::memory::anchor::TaggedHash;
use collective::verify::status::{Change, WorktreeStatus};
use serde_json::json;

use super::{MapBackend, resolve_worktree_map, slice_committed};
use crate::agent_surgical_map::{MapFiles, MapQuery, MapSource, SurgicalMap};
use crate::cartography::{
    BlobIndex, BlobKey, DEFAULT_CACHE_BYTES, DEFAULT_TREE_CACHE_BYTES, RepoTreeSymbolCaches,
    SharedBlobCache, SkipCause, TreeReader, TreeSymbols, index_tree_symbols_with,
};
use crate::git_reader::{
    BlobRead, GitReadError, ObjectId, ReaderPool, Skipped, TreeFile, TreeListing, should_reopen,
};

const HASH: &str = "sha256-ast1:4444444444444444444444444444444444444444444444444444444444444444";

fn oid(n: u8) -> ObjectId {
    ObjectId::parse(&format!("{n:02x}").repeat(20)).expect("oid")
}

fn sym(name: &str, start: u32, end: u32) -> SymbolRecord {
    SymbolRecord {
        qualname: name.to_owned(),
        kind: SymbolKind::Fn,
        hash: TaggedHash::parse(HASH).expect("hash"),
        lines: LineSpan { start, end },
    }
}

#[derive(Default)]
struct Counters {
    reader_opens: AtomicUsize,
    tree_of_calls: AtomicUsize,
    ls_tree_calls: AtomicUsize,
    manifest_reads: AtomicUsize,
    dirty_reads: Mutex<Vec<String>>,
    dirty_index_calls: AtomicUsize,
}

struct FakeGitReader {
    commit_trees: HashMap<ObjectId, ObjectId>,
    trees: HashMap<ObjectId, Vec<TreeFile>>,
    blobs: HashMap<ObjectId, BlobRead>,
    counters: Arc<Counters>,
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

struct Harness {
    repo_dir: PathBuf,
    blob_cache: SharedBlobCache,
    tree_caches: RepoTreeSymbolCaches,
    readers: ReaderPool<FakeGitReader>,
    commit_trees: Mutex<HashMap<ObjectId, ObjectId>>,
    trees: Mutex<HashMap<ObjectId, Vec<TreeFile>>>,
    blobs: Mutex<HashMap<ObjectId, BlobRead>>,
    status: Mutex<WorktreeStatus>,
    dirty_files: Mutex<HashMap<String, Result<String, String>>>,
    counters: Arc<Counters>,
}

impl std::fmt::Debug for Harness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Harness")
    }
}

impl Harness {
    fn new() -> Self {
        Self {
            repo_dir: PathBuf::from("/fake/repo/.git/objects"),
            blob_cache: SharedBlobCache::new(DEFAULT_CACHE_BYTES),
            tree_caches: RepoTreeSymbolCaches::new(DEFAULT_TREE_CACHE_BYTES),
            readers: ReaderPool::default(),
            commit_trees: Mutex::new(HashMap::new()),
            trees: Mutex::new(HashMap::new()),
            blobs: Mutex::new(HashMap::new()),
            status: Mutex::new(WorktreeStatus::default()),
            dirty_files: Mutex::new(HashMap::new()),
            counters: Arc::new(Counters::default()),
        }
    }

    fn seed_cached_blob(&self, blob: ObjectId, fn_name: &str) {
        let _ = self.blob_cache.insert_batch(vec![(
            BlobKey::current(blob),
            BlobIndex::Symbols {
                symbols: vec![sym(fn_name, 1, 3)],
                refs: FileRefs::default(),
            },
        )]);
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

    fn set_status(&self, status: WorktreeStatus) {
        *self.status.lock().unwrap() = status;
    }

    fn set_dirty(&self, path: &str, content: Result<&str, &str>) {
        self.dirty_files.lock().unwrap().insert(
            path.to_owned(),
            content.map(str::to_owned).map_err(str::to_owned),
        );
    }
}

impl MapBackend for Harness {
    fn status(&self) -> Result<WorktreeStatus, String> {
        Ok(self.status.lock().unwrap().clone())
    }

    fn committed(&self, head: &str) -> Result<Arc<TreeSymbols>, String> {
        let commit = ObjectId::parse(head).map_err(|err| err.to_string())?;
        let tree_cache = self.tree_caches.for_repo(&self.repo_dir);
        if let Some(cached) = tree_cache.get_by_commit(&commit) {
            return Ok(cached);
        }
        self.readers
            .with_reader(
                &self.repo_dir,
                || {
                    self.counters.reader_opens.fetch_add(1, Ordering::SeqCst);
                    Ok(FakeGitReader {
                        commit_trees: self.commit_trees.lock().unwrap().clone(),
                        trees: self.trees.lock().unwrap().clone(),
                        blobs: self.blobs.lock().unwrap().clone(),
                        counters: Arc::clone(&self.counters),
                    })
                },
                should_reopen,
                |reader| {
                    let tree = reader.tree_of(commit)?;
                    if let Some(cached) = tree_cache.get(&tree) {
                        tree_cache.record_commit_tree(commit, tree);
                        return Ok(cached);
                    }
                    let launch = || -> Command { panic!("unexpected helper spawn") };
                    let symbols = index_tree_symbols_with(
                        reader,
                        &self.blob_cache,
                        &launch,
                        Duration::from_secs(1),
                        tree,
                    )
                    .map_err(|err| match err {
                        crate::cartography::TreeIndexError::Git(git) => git,
                        crate::cartography::TreeIndexError::Indexer(idx) => GitReadError::Failed {
                            command: "indexer",
                            detail: idx.to_string(),
                        },
                    })?;
                    Ok(tree_cache.insert(Some(commit), symbols))
                },
            )
            .map_err(|err| err.to_string())
    }

    fn read_dirty(&self, paths: &[&str]) -> Vec<Result<(String, String), String>> {
        let mut recorded = self.counters.dirty_reads.lock().unwrap();
        let dirty = self.dirty_files.lock().unwrap();
        paths
            .iter()
            .map(|&path| {
                recorded.push(path.to_owned());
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
            .map(|bytes| {
                let text = std::str::from_utf8(bytes).unwrap_or("");
                if text.contains("BROKEN") {
                    BlobIndex::Skipped(SkipCause::Crashed)
                } else {
                    let name = text.trim().to_owned();
                    BlobIndex::Symbols {
                        symbols: vec![sym(&name, 1, 2)],
                        refs: FileRefs::default(),
                    }
                }
            })
            .collect())
    }
}

impl MapSource for Harness {
    fn files(&self, query: MapQuery<'_>) -> Result<MapFiles, String> {
        resolve_worktree_map(self, query)
    }
}

fn status_with(head: ObjectId, changes: Vec<(&str, bool)>) -> WorktreeStatus {
    WorktreeStatus {
        head: Some(head.as_str().to_owned()),
        changes: changes
            .into_iter()
            .map(|(path, deleted)| Change {
                path: path.to_owned(),
                deleted,
            })
            .collect(),
        ..WorktreeStatus::default()
    }
}

/// Regression test: a second paginated `repo_map` call on the same `HEAD` runs
/// zero `GitReader::open`, zero `ls-tree`, zero `Cargo.toml` reads, and reads
/// zero dirty files outside `path_prefix` or `after`.
#[test]
fn paginated_and_prefix_calls_reuse_cache_and_scope_dirty_reads() {
    let harness = Arc::new(Harness::new());
    let (commit, tree, manifest_blob) = (oid(1), oid(2), oid(3));
    let (a1, a2, b1) = (oid(10), oid(11), oid(12));

    harness.blobs.lock().unwrap().insert(
        manifest_blob,
        BlobRead::Bytes(b"[package]\nname = \"demo\"\n".to_vec()),
    );
    harness.seed_cached_blob(a1, "alpha_one");
    harness.seed_cached_blob(a2, "alpha_two");
    harness.seed_cached_blob(b1, "beta_one");
    harness.add_commit(
        commit,
        tree,
        vec![
            ("Cargo.toml", manifest_blob),
            ("crates/a/Cargo.toml", manifest_blob),
            ("crates/a/src/a1.rs", a1),
            ("crates/a/src/a2.rs", a2),
            ("crates/b/src/b1.rs", b1),
        ],
    );
    harness.set_status(status_with(commit, vec![("crates/b/src/b1.rs", false)]));
    harness.set_dirty("crates/b/src/b1.rs", Ok("beta_edited"));

    let map = SurgicalMap::new(Box::new(ArcHarness(Arc::clone(&harness))));
    let page1 = map
        .repo_map(&json!({ "path_prefix": "crates/a/", "max_bytes": 55 }))
        .unwrap();
    assert!(page1.contains("crates/a/src/a1.rs"), "{page1}");
    assert!(
        page1.contains("next page: repo_map after=crates/a/src/a1.rs"),
        "{page1}"
    );
    assert_eq!(harness.counters.reader_opens.load(Ordering::SeqCst), 1);
    assert_eq!(harness.counters.ls_tree_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.counters.manifest_reads.load(Ordering::SeqCst), 0);
    assert!(harness.counters.dirty_reads.lock().unwrap().is_empty());
    assert_eq!(harness.counters.dirty_index_calls.load(Ordering::SeqCst), 0);

    let page2 = map
        .repo_map(&json!({
            "path_prefix": "crates/a/",
            "after": "crates/a/src/a1.rs",
            "max_bytes": 55
        }))
        .unwrap();
    assert!(page2.contains("crates/a/src/a2.rs"), "{page2}");
    assert!(!page2.contains("next page:"), "{page2}");
    assert_eq!(harness.counters.reader_opens.load(Ordering::SeqCst), 1);
    assert_eq!(harness.counters.tree_of_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.counters.ls_tree_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.counters.manifest_reads.load(Ordering::SeqCst), 0);
    assert!(harness.counters.dirty_reads.lock().unwrap().is_empty());

    let b_map = map
        .repo_map(&json!({ "path_prefix": "crates/b/" }))
        .unwrap();
    assert!(b_map.contains("fn beta_edited"), "{b_map}");
    assert_eq!(
        *harness.counters.dirty_reads.lock().unwrap(),
        vec!["crates/b/src/b1.rs".to_owned()]
    );
    assert_eq!(harness.counters.dirty_index_calls.load(Ordering::SeqCst), 1);
}

/// Modifying or deleting a previously skipped committed path keeps `unindexed`
/// exact, and moving `HEAD` reuses the open reader without reopening it.
#[test]
fn skipped_committed_paths_and_head_transitions_stay_exact() {
    let harness = Arc::new(Harness::new());
    let (commit1, tree1, commit2, tree2) = (oid(20), oid(21), oid(22), oid(23));
    let (good, big) = (oid(24), oid(25));

    harness.seed_cached_blob(good, "ok_fn");
    harness
        .blobs
        .lock()
        .unwrap()
        .insert(big, BlobRead::TooLarge { size: 99_999_999 });
    harness.add_commit(
        commit1,
        tree1,
        vec![("src/a.rs", good), ("src/bad.rs", big)],
    );
    harness.add_commit(commit2, tree2, vec![("src/a.rs", good)]);

    harness.set_status(status_with(commit1, vec![]));
    let map = SurgicalMap::new(Box::new(ArcHarness(Arc::clone(&harness))));
    let clean = map.repo_map(&json!({})).unwrap();
    assert!(
        clean.contains("1 Rust files could not be indexed"),
        "{clean}"
    );

    harness.set_status(status_with(commit1, vec![("src/bad.rs", false)]));
    harness.set_dirty("src/bad.rs", Ok("fixed_fn"));
    let fixed = map.repo_map(&json!({})).unwrap();
    assert!(fixed.contains("fn fixed_fn"), "{fixed}");
    assert!(!fixed.contains("could not be indexed"), "{fixed}");

    harness.set_status(status_with(commit1, vec![("src/bad.rs", true)]));
    let deleted = map.repo_map(&json!({})).unwrap();
    assert!(!deleted.contains("src/bad.rs"), "{deleted}");
    assert!(!deleted.contains("could not be indexed"), "{deleted}");

    harness.set_status(status_with(commit2, vec![]));
    let moved = map.repo_map(&json!({})).unwrap();
    assert!(moved.starts_with("MAP 1 files, 1 symbols\n"), "{moved}");
    assert_eq!(harness.counters.reader_opens.load(Ordering::SeqCst), 1);
    assert_eq!(harness.counters.ls_tree_calls.load(Ordering::SeqCst), 2);
}

/// Truncated `git status` refuses before touching committed trees or dirty reads.
#[test]
fn truncated_status_refuses_immediately() {
    let harness = Harness::new();
    harness.set_status(WorktreeStatus {
        head: Some(oid(1).as_str().to_owned()),
        truncated: true,
        ..WorktreeStatus::default()
    });
    let err = resolve_worktree_map(&harness, MapQuery::default()).unwrap_err();
    assert!(err.contains("files changed"), "{err}");
    assert_eq!(harness.counters.reader_opens.load(Ordering::SeqCst), 0);
}

/// `slice_committed` matches `MapQuery::matches` across edge cases including
/// disjoint `path_prefix` and `after` (must never panic in `BTreeMap::range`).
#[test]
fn slice_committed_handles_disjoint_and_unicode_bounds() {
    let mut files = BTreeMap::new();
    for path in [
        "a/1.rs",
        "crates/a/lib.rs",
        "crates/a/z.rs",
        "crates/b/lib.rs",
        "z/9.rs",
    ] {
        files.insert(
            path.to_owned(),
            FileSymbols::new(path.to_owned(), vec![sym("f", 1, 2)]).unwrap(),
        );
    }
    let committed = TreeSymbols {
        tree: oid(99),
        files,
        skipped: BTreeSet::from(["crates/a/bad.rs".to_owned(), "crates/b/bad.rs".to_owned()]),
    };

    for (prefix, after) in [
        ("", None),
        ("", Some("crates/a/lib.rs")),
        ("crates/a/", None),
        ("crates/a/", Some("a/1.rs")),
        ("crates/a/", Some("crates/a/")),
        ("crates/a/", Some("crates/a/lib.rs")),
        ("crates/a/", Some("crates/b/lib.rs")), // disjoint: after > prefix upper bound
        ("\u{10FFFF}", None),
    ] {
        let query = MapQuery {
            path_prefix: prefix,
            after,
        };
        let (sliced_files, sliced_skipped) = slice_committed(&committed, query);
        let expected_files: Vec<&str> = committed
            .files
            .keys()
            .filter(|p| query.matches(p))
            .map(String::as_str)
            .collect();
        let actual_files: Vec<&str> = sliced_files.keys().map(String::as_str).collect();
        assert_eq!(
            actual_files, expected_files,
            "prefix={prefix:?} after={after:?}"
        );
        let expected_skipped: Vec<&str> = committed
            .skipped
            .iter()
            .filter(|p| query.matches(p))
            .map(String::as_str)
            .collect();
        let actual_skipped: Vec<&str> = sliced_skipped.iter().map(String::as_str).collect();
        assert_eq!(
            actual_skipped, expected_skipped,
            "skipped prefix={prefix:?} after={after:?}"
        );
    }
}

#[derive(Debug)]
struct ArcHarness(Arc<Harness>);

impl MapSource for ArcHarness {
    fn files(&self, query: MapQuery<'_>) -> Result<MapFiles, String> {
        self.0.files(query)
    }
}
