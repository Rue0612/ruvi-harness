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
    SharedBlobCache, SkipCause, TreeReader, TreeSymbols, index_tree_symbols,
};
use crate::git_reader::{
    BlobRead, GitReadError, ObjectId, ObjectReader, ReaderPool, SharedReader, Skipped, TreeChange,
    TreeDiff, TreeFile, TreeListing,
};
use crate::review::{BlobSource, build_plan};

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

fn not_found(id: ObjectId, expected: &'static str) -> GitReadError {
    GitReadError::NotFound { id, expected }
}

impl ObjectReader for FakeGitReader {
    fn tree_of(&mut self, commit: ObjectId) -> Result<ObjectId, GitReadError> {
        self.counters.tree_of_calls.fetch_add(1, Ordering::SeqCst);
        let err = || not_found(commit, "commit");
        self.commit_trees.get(&commit).copied().ok_or_else(err)
    }
    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        TreeReader::read_blob(self, blob)
    }
    fn list_tree(&mut self, tree: ObjectId) -> Result<TreeListing, GitReadError> {
        TreeReader::list_tree(self, tree)
    }
    fn changed_files(&mut self, _old: ObjectId, new: ObjectId) -> Result<TreeDiff, GitReadError> {
        let skipped = Skipped::default();
        let changes = TreeReader::list_tree(self, new)?
            .files
            .into_iter()
            .map(|f| {
                let (path, old, new) = (f.path, None, Some(f.blob));
                TreeChange { path, old, new }
            })
            .collect();
        Ok(TreeDiff { changes, skipped })
    }
    fn history(&mut self, _commit: ObjectId) -> Result<Vec<TreeDiff>, GitReadError> {
        Ok(Vec::new())
    }
}

impl BlobSource for FakeGitReader {
    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        TreeReader::read_blob(self, blob)
    }
}

impl TreeReader for FakeGitReader {
    fn list_tree(&mut self, tree: ObjectId) -> Result<TreeListing, GitReadError> {
        self.counters.ls_tree_calls.fetch_add(1, Ordering::SeqCst);
        let err = || not_found(tree, "tree");
        let files = self.trees.get(&tree).cloned().ok_or_else(err)?;
        let skipped = Skipped::default();
        Ok(TreeListing { files, skipped })
    }

    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        if let Some(BlobRead::Bytes(bytes)) = self.blobs.get(&blob)
            && bytes.starts_with(b"[package]")
        {
            self.counters.manifest_reads.fetch_add(1, Ordering::SeqCst);
        }
        let err = || not_found(blob, "blob");
        self.blobs.get(&blob).cloned().ok_or_else(err)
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
        let executable = false;
        let entries = files
            .into_iter()
            .map(|(path, blob)| TreeFile {
                path: path.to_owned(),
                blob,
                executable,
            })
            .collect();
        self.trees.lock().unwrap().insert(tree, entries);
    }

    fn add_blob(&self, blob: ObjectId, read: BlobRead) {
        self.blobs.lock().unwrap().insert(blob, read);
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

    fn shared_reader(
        &self,
    ) -> SharedReader<FakeGitReader, impl Fn() -> Result<FakeGitReader, GitReadError> + '_> {
        self.readers.reader(&self.repo_dir, || {
            self.counters.reader_opens.fetch_add(1, Ordering::SeqCst);
            Ok(FakeGitReader {
                commit_trees: self.commit_trees.lock().unwrap().clone(),
                trees: self.trees.lock().unwrap().clone(),
                blobs: self.blobs.lock().unwrap().clone(),
                counters: Arc::clone(&self.counters),
            })
        })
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
        let mut reader = self.shared_reader();
        let tree = ObjectReader::tree_of(&mut reader, commit).map_err(|err| err.to_string())?;
        if let Some(cached) = tree_cache.get(&tree) {
            tree_cache.record_commit_tree(commit, tree);
            return Ok(cached);
        }
        let launch = || -> Command { panic!("unexpected helper spawn") };
        let timeout = Duration::from_secs(1);
        let symbols = index_tree_symbols(&mut reader, &self.blob_cache, &launch, timeout, tree)
            .map_err(|err| err.to_string())?;
        Ok(tree_cache.insert(Some(commit), symbols))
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
        let refs = FileRefs::default();
        Ok(blobs
            .iter()
            .map(|bytes| {
                let text = std::str::from_utf8(bytes).unwrap_or("");
                if text.contains("BROKEN") {
                    BlobIndex::Skipped(SkipCause::Crashed)
                } else {
                    let symbols = vec![sym(text.trim(), 1, 2)];
                    BlobIndex::Symbols {
                        symbols,
                        refs: refs.clone(),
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
    let changes = changes
        .into_iter()
        .map(|(p, deleted)| Change {
            path: p.to_owned(),
            deleted,
        })
        .collect();
    WorktreeStatus {
        head: Some(head.as_str().to_owned()),
        changes,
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

    harness.add_blob(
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
    let dirty = harness.counters.dirty_reads.lock().unwrap().clone();
    assert_eq!(dirty, vec!["crates/b/src/b1.rs"]);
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
    harness.add_blob(big, BlobRead::TooLarge { size: 99_999_999 });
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
    let paths = [
        "a/1.rs",
        "crates/a/lib.rs",
        "crates/a/z.rs",
        "crates/b/lib.rs",
        "z/9.rs",
    ];
    for path in paths {
        let sym_file = FileSymbols::new(path.to_owned(), vec![sym("f", 1, 2)]).unwrap();
        files.insert(path.to_owned(), sym_file);
    }
    let committed = TreeSymbols {
        tree: oid(99),
        files,
        skipped: BTreeSet::from(["crates/a/bad.rs".to_owned(), "crates/b/bad.rs".to_owned()]),
        retryable: false,
    };

    for (path_prefix, after) in [
        ("", None),
        ("", Some("crates/a/lib.rs")),
        ("crates/a/", None),
        ("crates/a/", Some("a/1.rs")),
        ("crates/a/", Some("crates/a/")),
        ("crates/a/", Some("crates/a/lib.rs")),
        ("crates/a/", Some("crates/b/lib.rs")), // disjoint: after > prefix upper bound
        ("\u{10FFFF}", None),
    ] {
        let query = MapQuery { path_prefix, after };
        let (sliced_files, sliced_skipped) = slice_committed(&committed, query);
        let expected_files: Vec<&str> = committed
            .files
            .keys()
            .filter(|p| query.matches(p))
            .map(String::as_str)
            .collect();
        let actual_files: Vec<&str> = sliced_files.keys().map(String::as_str).collect();
        assert_eq!(actual_files, expected_files, "{path_prefix:?} {after:?}");
        let expected_skipped: Vec<&str> = committed
            .skipped
            .iter()
            .filter(|p| query.matches(p))
            .map(String::as_str)
            .collect();
        let actual_skipped: Vec<&str> = sliced_skipped.iter().map(String::as_str).collect();
        assert_eq!(
            actual_skipped, expected_skipped,
            "{path_prefix:?} {after:?}"
        );
    }
}

#[test]
fn shared_reader_reuses_open_across_object_reader_and_blob_source() {
    let h = Harness::new();
    let (c, t, b) = (oid(40), oid(41), oid(42));
    h.add_blob(b, BlobRead::Bytes(b"fn a() {}\n".to_vec()));
    h.add_commit(c, t, vec![("src/lib.rs", b)]);
    let mut r1 = h.shared_reader();
    let tree = ObjectReader::tree_of(&mut r1, c).unwrap();
    let diff = ObjectReader::changed_files(&mut r1, tree, tree).unwrap();
    let mut r2 = h.shared_reader();
    assert_eq!(build_plan(&mut r2, diff).unwrap().changes.len(), 1);
    assert_eq!(h.counters.reader_opens.load(Ordering::SeqCst), 1);
}

#[derive(Debug)]
struct ArcHarness(Arc<Harness>);

impl MapSource for ArcHarness {
    fn files(&self, query: MapQuery<'_>) -> Result<MapFiles, String> {
        self.0.files(query)
    }
}
