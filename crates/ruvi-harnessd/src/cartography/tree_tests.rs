//! Concurrency and caching behavior of [`index_tree_with`].

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Barrier, mpsc};
use std::time::Duration;

use collective::cartography::refs::FileRefs;
use collective::cartography::symbol::{LineSpan, SymbolKind, SymbolRecord};
use collective::cartography::wire::{self, BlobResult, Hello};
use collective::memory::anchor::TaggedHash;

use super::{FileIndex, TreeReader, index_tree_symbols, index_tree_with};
use crate::cartography::{BlobIndex, BlobKey, DEFAULT_CACHE_BYTES, SharedBlobCache, SkipCause};
use crate::git_reader::{
    BlobRead, GitReadError, ObjectId, ReaderPool, Skipped, TreeFile, TreeListing,
};

/// A valid `sha256-ast1` hash for test records.
const HASH: &str = "sha256-ast1:2222222222222222222222222222222222222222222222222222222222222222";
/// Bound for synchronization waits so a lock-held regression fails fast.
const SYNC_TIMEOUT: Duration = Duration::from_secs(2);
/// Timeout used for normal mock helper responses.
const TEST_TIMEOUT: Duration = Duration::from_secs(2);

fn id(n: u8) -> ObjectId {
    let hex = format!("{n:02x}").repeat(20);
    ObjectId::parse(&hex).expect("valid object id")
}

fn symbol_record(name: &str) -> SymbolRecord {
    SymbolRecord {
        qualname: name.to_owned(),
        kind: SymbolKind::Fn,
        hash: TaggedHash::parse(HASH).expect("valid hash"),
        lines: LineSpan { start: 1, end: 2 },
    }
}

fn sample_symbols(name: &str) -> BlobIndex {
    BlobIndex::Symbols {
        symbols: vec![symbol_record(name)],
        refs: FileRefs::default(),
    }
}

/// In-memory [`TreeReader`] so concurrency tests run without sandboxes.
struct MockReader {
    trees: HashMap<ObjectId, Vec<TreeFile>>,
    blobs: HashMap<ObjectId, BlobRead>,
}

impl MockReader {
    fn new() -> Self {
        Self {
            trees: HashMap::new(),
            blobs: HashMap::new(),
        }
    }

    fn add_tree(&mut self, tree: ObjectId, files: Vec<(&str, ObjectId)>) {
        let entries = files
            .into_iter()
            .map(|(path, blob)| TreeFile {
                path: path.to_owned(),
                blob,
                executable: false,
            })
            .collect();
        self.trees.insert(tree, entries);
    }

    fn add_blob(&mut self, blob: ObjectId, content: BlobRead) {
        self.blobs.insert(blob, content);
    }
}

impl TreeReader for MockReader {
    fn list_tree(&mut self, tree: ObjectId) -> Result<TreeListing, GitReadError> {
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
        self.blobs
            .get(&blob)
            .cloned()
            .ok_or(GitReadError::NotFound {
                id: blob,
                expected: "blob",
            })
    }
}

/// Writes a framed [`Hello`] followed by `results` so `cat <path>` acts as a
/// deterministic, cross-platform mock indexer helper.
fn write_helper_response(path: &Path, results: &[BlobResult]) {
    let mut file = std::fs::File::create(path).expect("create response file");
    let hello = wire::encode_json(&Hello::current()).expect("encode hello");
    wire::write_frame(&mut file, &hello).expect("write hello");
    for result in results {
        let payload = wire::encode_json(result).expect("encode result");
        wire::write_frame(&mut file, &payload).expect("write result");
    }
    file.flush().expect("flush response");
}

fn cat_command(path: &Path) -> Command {
    let mut command = Command::new("cat");
    command.arg(path);
    command
}

/// Regression test: while one `index_tree` call is blocked inside its `launch`
/// helper on a cache miss, a second `index_tree` call on cached blobs completes
/// immediately without waiting for the blocked helper.
///
/// If the cache mutex were held across `index_tree`, thread 2 would block on
/// the mutex until `SYNC_TIMEOUT` expires and fail this test.
#[test]
fn cached_index_tree_does_not_block_behind_active_helper() {
    let dir = tempfile::tempdir().expect("temp dir");
    let response_path = dir.path().join("miss.bin");
    write_helper_response(
        &response_path,
        &[BlobResult::Ok {
            symbols: vec![symbol_record("missed")],
            refs: FileRefs::default(),
        }],
    );

    let cache = SharedBlobCache::new(DEFAULT_CACHE_BYTES);
    let cached_blob = id(1);
    let miss_blob = id(2);
    let cached_tree = id(10);
    let miss_tree = id(20);
    let _ = cache.insert_batch(vec![(
        BlobKey::current(cached_blob),
        sample_symbols("cached_fn"),
    )]);

    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (hit_done_tx, hit_done_rx) = mpsc::channel();

    let cache_miss = cache.clone();
    let miss_response = response_path.clone();
    let miss_thread = std::thread::spawn(move || {
        let mut reader = MockReader::new();
        reader.add_tree(miss_tree, vec![("src/miss.rs", miss_blob)]);
        reader.add_blob(miss_blob, BlobRead::Bytes(b"pub fn missed() {}".to_vec()));
        let launch = || {
            entered_tx.send(()).expect("signal helper entry");
            release_rx
                .recv_timeout(SYNC_TIMEOUT)
                .expect("main thread releases blocked helper");
            cat_command(&miss_response)
        };
        index_tree_with(&mut reader, &cache_miss, &launch, TEST_TIMEOUT, miss_tree)
            .expect("miss index succeeds")
    });

    entered_rx
        .recv_timeout(SYNC_TIMEOUT)
        .expect("miss thread entered launch helper");

    let cache_hit = cache.clone();
    let hit_thread = std::thread::spawn(move || {
        let mut reader = MockReader::new();
        reader.add_tree(cached_tree, vec![("src/hit.rs", cached_blob)]);
        let launch = || -> Command { panic!("cache hit must not spawn helper") };
        let index = index_tree_with(&mut reader, &cache_hit, &launch, TEST_TIMEOUT, cached_tree)
            .expect("hit index succeeds");
        hit_done_tx.send(()).expect("signal hit completion");
        index
    });

    // Thread 2 must finish BEFORE we release thread 1's blocked helper.
    let hit_completed = hit_done_rx.recv_timeout(SYNC_TIMEOUT);
    let _ = release_tx.send(());

    assert!(
        hit_completed.is_ok(),
        "cache-hit index_tree stalled behind blocked helper (cache mutex held across I/O?)"
    );

    let hit_index = hit_thread.join().expect("hit thread");
    let miss_index = miss_thread.join().expect("miss thread");
    assert!(matches!(
        &hit_index.files["src/hit.rs"],
        FileIndex::Symbols { symbols, .. } if symbols.symbols()[0].qualname == "cached_fn"
    ));
    assert!(matches!(
        &miss_index.files["src/miss.rs"],
        FileIndex::Symbols { symbols, .. } if symbols.symbols()[0].qualname == "missed"
    ));
    assert_eq!(cache.len(), 2);
}

/// Two concurrent `index_tree` calls on disjoint uncached blobs both enter
/// their `launch` helpers in parallel without serializing on the cache mutex.
#[test]
fn disjoint_cache_misses_run_helpers_in_parallel() {
    let dir = tempfile::tempdir().expect("temp dir");
    let resp_a = dir.path().join("a.bin");
    let resp_b = dir.path().join("b.bin");
    write_helper_response(
        &resp_a,
        &[BlobResult::Ok {
            symbols: vec![symbol_record("alpha")],
            refs: FileRefs::default(),
        }],
    );
    write_helper_response(
        &resp_b,
        &[BlobResult::Ok {
            symbols: vec![symbol_record("beta")],
            refs: FileRefs::default(),
        }],
    );

    let cache = SharedBlobCache::new(DEFAULT_CACHE_BYTES);
    let barrier = Arc::new(Barrier::new(2));

    let run = |tree_id: u8, blob_id: u8, path: &'static str, resp: std::path::PathBuf| {
        let cache = cache.clone();
        let barrier = Arc::clone(&barrier);
        std::thread::spawn(move || {
            let mut reader = MockReader::new();
            let tree = id(tree_id);
            let blob = id(blob_id);
            reader.add_tree(tree, vec![(path, blob)]);
            reader.add_blob(blob, BlobRead::Bytes(b"pub fn f() {}".to_vec()));
            let launch = || {
                barrier.wait();
                cat_command(&resp)
            };
            index_tree_with(&mut reader, &cache, &launch, TEST_TIMEOUT, tree)
                .expect("parallel miss succeeds")
        })
    };

    let t1 = run(31, 41, "src/a.rs", resp_a);
    let t2 = run(32, 42, "src/b.rs", resp_b);

    let i1 = t1.join().expect("thread 1");
    let i2 = t2.join().expect("thread 2");
    assert!(matches!(
        &i1.files["src/a.rs"],
        FileIndex::Symbols { symbols, .. } if symbols.symbols()[0].qualname == "alpha"
    ));
    assert!(matches!(
        &i2.files["src/b.rs"],
        FileIndex::Symbols { symbols, .. } if symbols.symbols()[0].qualname == "beta"
    ));
    assert_eq!(cache.len(), 2);
}

/// Deterministic `TooLarge` skips are cached, while `TimedOut` skips are not.
#[test]
fn caches_too_large_but_not_timed_out() {
    let dir = tempfile::tempdir().expect("temp dir");
    let hello_only = dir.path().join("hello.bin");
    write_helper_response(&hello_only, &[]);

    let cache = SharedBlobCache::new(DEFAULT_CACHE_BYTES);
    let tree = id(50);
    let big_blob = id(51);
    let slow_blob = id(52);
    let mut reader = MockReader::new();
    reader.add_tree(
        tree,
        vec![("src/big.rs", big_blob), ("src/slow.rs", slow_blob)],
    );
    reader.add_blob(big_blob, BlobRead::TooLarge { size: 99_999_999 });
    reader.add_blob(slow_blob, BlobRead::Bytes(b"pub fn slow() {}".to_vec()));

    let launch = || {
        let mut command = Command::new("sh");
        command
            .args(["-c", r#"cat "$1"; exec sleep 60"#, "_"])
            .arg(&hello_only);
        command
    };

    let index = index_tree_with(
        &mut reader,
        &cache,
        &launch,
        Duration::from_millis(100),
        tree,
    )
    .expect("index finishes with skips");

    assert!(matches!(
        index.files["src/big.rs"],
        FileIndex::Skipped(SkipCause::TooLarge)
    ));
    assert!(matches!(
        index.files["src/slow.rs"],
        FileIndex::Skipped(SkipCause::TimedOut)
    ));
    assert_eq!(
        cache.len(),
        1,
        "only TooLarge should be cached, not TimedOut"
    );
    let hits = cache.get_batch(&[BlobKey::current(big_blob), BlobKey::current(slow_blob)]);
    assert_eq!(
        hits[0].as_deref(),
        Some(&BlobIndex::Skipped(SkipCause::TooLarge))
    );
    assert_eq!(hits[1], None);

    let symbols = index_tree_symbols(
        &mut reader,
        &cache,
        &launch,
        Duration::from_millis(100),
        tree,
    )
    .expect("index finishes with skips");
    assert_eq!(symbols.skipped.len(), 2);
    assert!(symbols.retryable, "a missed deadline is worth another try");
}

/// `index_tree_symbols` skips `Cargo.toml` manifests, reuses `SharedBlobCache`,
/// and records skipped Rust paths without cloning `FileRefs`.
#[test]
fn symbols_only_indexing_skips_manifests_and_tracks_skipped_paths() {
    let cache = SharedBlobCache::new(DEFAULT_CACHE_BYTES);
    let tree = id(60);
    let good_blob = id(61);
    let manifest_blob = id(62);
    let big_blob = id(63);
    let _ = cache.insert_batch(vec![(BlobKey::current(good_blob), sample_symbols("kept"))]);

    let mut reader = MockReader::new();
    reader.add_tree(
        tree,
        vec![
            ("Cargo.toml", manifest_blob),
            ("crates/a/Cargo.toml", manifest_blob),
            ("src/lib.rs", good_blob),
            ("src/big.rs", big_blob),
        ],
    );
    // Do NOT add `manifest_blob` to `reader.blobs`: if `index_tree_symbols`
    // tried to read any `Cargo.toml`, `MockReader::read_blob` would return NotFound.
    reader.add_blob(big_blob, BlobRead::TooLarge { size: 99_999_999 });

    let launch = || -> Command { panic!("no helper spawn expected for cached + TooLarge blobs") };
    let symbols = index_tree_symbols(&mut reader, &cache, &launch, TEST_TIMEOUT, tree).unwrap();

    assert_eq!(symbols.tree, tree);
    assert_eq!(symbols.files.len(), 1);
    assert_eq!(symbols.files["src/lib.rs"].symbols()[0].qualname, "kept");
    assert!(symbols.skipped.contains("src/big.rs"));
    assert_eq!(symbols.skipped.len(), 1);
    assert!(!symbols.retryable, "the same file would be skipped again");
}

/// While one agent's tree is parsed, another agent of the same repository can
/// use its shared reader: the lock is held for each git request alone.
#[test]
fn the_shared_reader_is_free_while_files_are_parsed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let response = dir.path().join("a.bin");
    write_helper_response(
        &response,
        &[BlobResult::Ok {
            symbols: vec![symbol_record("a")],
            refs: FileRefs::default(),
        }],
    );
    let (tree, blob) = (id(70), id(71));
    let open = move || {
        let mut reader = MockReader::new();
        reader.add_tree(tree, vec![("src/a.rs", blob)]);
        reader.add_blob(blob, BlobRead::Bytes(b"pub fn a() {}".to_vec()));
        Ok(reader)
    };
    let pool = ReaderPool::default();
    let repo = Path::new("/repo/.git/objects");
    let launch = || {
        let (done_tx, done_rx) = mpsc::channel();
        let mut other = pool.reader(repo, open);
        std::thread::spawn(move || {
            let _ = done_tx.send(other.list_tree(tree).is_ok());
        });
        assert_eq!(done_rx.recv_timeout(SYNC_TIMEOUT), Ok(true));
        cat_command(&response)
    };
    let cache = SharedBlobCache::new(DEFAULT_CACHE_BYTES);
    let symbols = index_tree_symbols(
        &mut pool.reader(repo, open),
        &cache,
        &launch,
        TEST_TIMEOUT,
        tree,
    )
    .expect("index");
    assert_eq!(symbols.files.len(), 1);
}
