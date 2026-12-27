//! Repeatable before-and-after benchmark comparing sequential uncached
//! `join_file_default` against batched `join_files_default` with cold and
//! `index_tree`-warmed [`SharedBlobCache`] using the real
//! `ruvi-harness-indexer` binary.
//!
//! Run in release mode after building `ruvi-harness-indexer`:
//! ```sh
//! cargo build -p ruvi-harness-indexer --release --locked
//! cargo test -p ruvi-harnessd --release --locked --lib bench_join_50_and_200_rust_files -- --ignored --nocapture
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use collective::cartography::symbol::FileSymbols;

use super::indexer::parse_blobs_with_launcher;
use super::{
    BatchFileSides, BlobInput, FileSides, JoinError, JoinOutcome, LineMergeOutcome, LineMerger,
    SideObjectIds, SymbolParser, join_file_default, join_files_default,
};
use crate::cartography::{
    DEFAULT_BLOB_TIMEOUT, DEFAULT_CACHE_BYTES, INDEXER_PROGRAM_NAME, MAX_BATCH_BYTES,
    SharedBlobCache, TreeReader, index_tree_with,
};
use crate::git_reader::{BlobRead, GitReadError, ObjectId, Skipped, TreeFile, TreeListing};

struct BenchFile {
    path: String,
    base: Vec<u8>,
    current: Vec<u8>,
    other: Vec<u8>,
    base_oid: ObjectId,
    current_oid: ObjectId,
    other_oid: ObjectId,
}

impl BenchFile {
    fn sides(&self) -> FileSides<'_> {
        FileSides {
            path: &self.path,
            base: Some(self.base.as_slice()),
            current: Some(self.current.as_slice()),
            other: Some(self.other.as_slice()),
        }
    }
}

type MergeKey = (Vec<u8>, Vec<u8>, Vec<u8>);

struct MapMerger {
    merged: HashMap<MergeKey, Vec<u8>>,
}

impl LineMerger for MapMerger {
    fn merge_3way(
        &self,
        base: &[u8],
        current: &[u8],
        other: &[u8],
    ) -> Result<LineMergeOutcome, JoinError> {
        let key = (base.to_vec(), current.to_vec(), other.to_vec());
        Ok(self
            .merged
            .get(&key)
            .cloned()
            .map_or(LineMergeOutcome::Conflict, LineMergeOutcome::Clean))
    }
}

struct CountingDirectParser {
    helper: PathBuf,
    cache: Option<SharedBlobCache>,
    spawns: AtomicUsize,
}

impl CountingDirectParser {
    fn new(helper: PathBuf, cache: Option<SharedBlobCache>) -> Self {
        Self {
            helper,
            cache,
            spawns: AtomicUsize::new(0),
        }
    }

    fn spawns(&self) -> usize {
        self.spawns.load(Ordering::SeqCst)
    }

    fn reset_spawns(&self) {
        self.spawns.store(0, Ordering::SeqCst);
    }
}

impl SymbolParser for CountingDirectParser {
    fn parse_rust_file(&self, path: &str, bytes: &[u8]) -> Result<Option<FileSymbols>, JoinError> {
        let mut results = self.parse_blobs(&[BlobInput {
            path,
            bytes,
            oid: None,
        }])?;
        Ok(results.pop().flatten())
    }

    fn parse_four_sides(
        &self,
        path: &str,
        sides: [&[u8]; 4],
    ) -> Result<[Option<FileSymbols>; 4], JoinError> {
        let inputs = sides.map(|bytes| BlobInput {
            path,
            bytes,
            oid: None,
        });
        let results = self.parse_blobs(&inputs)?;
        results.try_into().map_err(|_| JoinError::MergeFailed {
            detail: "unexpected parse_blobs result count".to_owned(),
        })
    }

    fn parse_blobs(&self, blobs: &[BlobInput<'_>]) -> Result<Vec<Option<FileSymbols>>, JoinError> {
        parse_blobs_with_launcher(
            &|| {
                self.spawns.fetch_add(1, Ordering::SeqCst);
                Command::new(&self.helper)
            },
            self.cache.as_ref(),
            DEFAULT_BLOB_TIMEOUT,
            MAX_BATCH_BYTES,
            blobs,
        )
    }
}

struct BenchTreeReader {
    trees: HashMap<ObjectId, Vec<TreeFile>>,
    blobs: HashMap<ObjectId, Vec<u8>>,
}

impl TreeReader for BenchTreeReader {
    fn list_tree(&mut self, tree: ObjectId) -> Result<TreeListing, GitReadError> {
        let files = self.trees.get(&tree).cloned().unwrap_or_default();
        Ok(TreeListing {
            files,
            skipped: Skipped::default(),
        })
    }

    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        let bytes = self.blobs.get(&blob).cloned().unwrap_or_default();
        Ok(BlobRead::Bytes(bytes))
    }
}

fn oid(tag: u8, idx: usize) -> ObjectId {
    let hex = format!("{tag:02x}{idx:038x}");
    ObjectId::parse(&hex).expect("valid synthetic object id")
}

fn render_module(idx: usize, alpha_val: usize, beta_val: usize) -> Vec<u8> {
    format!(
        "//! Synthetic module {idx} for batch-join benchmarking.\n\
         pub struct State{idx} {{\n\
             pub count: usize,\n\
             pub label: &'static str,\n\
         }}\n\
         impl State{idx} {{\n\
             pub fn new() -> Self {{\n\
                 Self {{ count: {idx}, label: \"mod_{idx}\" }}\n\
             }}\n\
             pub fn compute_alpha(&self, delta: usize) -> usize {{\n\
                 self.count.wrapping_add(delta).wrapping_add({alpha_val})\n\
             }}\n\
             pub fn compute_beta(&self, scale: usize) -> usize {{\n\
                 self.count.wrapping_mul(scale).wrapping_add({beta_val})\n\
             }}\n\
         }}\n\
         pub fn helper_a_{idx}(x: usize) -> usize {{ x + {alpha_val} }}\n\
         pub fn helper_b_{idx}(x: usize) -> usize {{ x + {beta_val} }}\n"
    )
    .into_bytes()
}

fn build_fixture(count: usize) -> (Vec<BenchFile>, MapMerger) {
    let mut files = Vec::with_capacity(count);
    let mut merged_map = HashMap::with_capacity(count);
    for idx in 0..count {
        let base = render_module(idx, 1, 10);
        let current = render_module(idx, 2, 10);
        let other = render_module(idx, 1, 20);
        let merged = render_module(idx, 2, 20);
        merged_map.insert((base.clone(), current.clone(), other.clone()), merged);
        files.push(BenchFile {
            path: format!("src/mod_{idx:03}.rs"),
            base,
            current,
            other,
            base_oid: oid(0x10, idx),
            current_oid: oid(0x20, idx),
            other_oid: oid(0x30, idx),
        });
    }
    (files, MapMerger { merged: merged_map })
}

fn find_indexer_binary() -> PathBuf {
    let exe = std::env::current_exe().expect("current_exe");
    for ancestor in exe.ancestors().skip(1) {
        let candidate = ancestor.join(INDEXER_PROGRAM_NAME);
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!(
        "ruvi-harness-indexer not found in ancestors of {}; build it first with \
         `cargo build -p ruvi-harness-indexer --release --locked`",
        exe.display()
    );
}

fn warm_cache_with_index_tree(
    helper: &Path,
    files: &[BenchFile],
    include_current: bool,
) -> SharedBlobCache {
    let cache = SharedBlobCache::new(DEFAULT_CACHE_BYTES);
    let base_tree = oid(0xa0, 0);
    let other_tree = oid(0xb0, 0);
    let current_tree = oid(0xc0, 0);
    let mut reader = BenchTreeReader {
        trees: HashMap::new(),
        blobs: HashMap::new(),
    };
    let mut base_entries = Vec::with_capacity(files.len());
    let mut other_entries = Vec::with_capacity(files.len());
    let mut current_entries = Vec::with_capacity(files.len());
    for file in files {
        base_entries.push(TreeFile {
            path: file.path.clone(),
            blob: file.base_oid,
            executable: false,
        });
        other_entries.push(TreeFile {
            path: file.path.clone(),
            blob: file.other_oid,
            executable: false,
        });
        reader.blobs.insert(file.base_oid, file.base.clone());
        reader.blobs.insert(file.other_oid, file.other.clone());
        if include_current {
            current_entries.push(TreeFile {
                path: file.path.clone(),
                blob: file.current_oid,
                executable: false,
            });
            reader.blobs.insert(file.current_oid, file.current.clone());
        }
    }
    reader.trees.insert(base_tree, base_entries);
    reader.trees.insert(other_tree, other_entries);
    if include_current {
        reader.trees.insert(current_tree, current_entries);
    }

    let launch = || Command::new(helper);
    index_tree_with(
        &mut reader,
        &cache,
        &launch,
        DEFAULT_BLOB_TIMEOUT,
        base_tree,
    )
    .expect("index base tree");
    index_tree_with(
        &mut reader,
        &cache,
        &launch,
        DEFAULT_BLOB_TIMEOUT,
        other_tree,
    )
    .expect("index other tree");
    if include_current {
        index_tree_with(
            &mut reader,
            &cache,
            &launch,
            DEFAULT_BLOB_TIMEOUT,
            current_tree,
        )
        .expect("index current tree");
    }
    cache
}

fn median_ms(mut times: Vec<Duration>) -> f64 {
    times.sort();
    times[times.len() / 2].as_secs_f64() * 1000.0
}

fn measure_baseline(
    helper: &Path,
    files: &[BenchFile],
    merger: &MapMerger,
    runs: usize,
) -> (f64, usize, Vec<JoinOutcome>) {
    let parser = CountingDirectParser::new(helper.to_path_buf(), None);
    let mut times = Vec::with_capacity(runs);
    let mut outcomes = Vec::new();
    let mut spawns = 0;
    for _ in 0..runs {
        parser.reset_spawns();
        let start = Instant::now();
        outcomes = files
            .iter()
            .map(|f| join_file_default(f.sides(), merger, &parser).expect("baseline join"))
            .collect();
        times.push(start.elapsed());
        spawns = parser.spawns();
    }
    (median_ms(times), spawns, outcomes)
}

fn measure_batch(
    files: &[BenchFile],
    merger: &MapMerger,
    parser: &CountingDirectParser,
    include_current_oid: bool,
    expected: &[JoinOutcome],
    runs: usize,
) -> (f64, usize) {
    let batch: Vec<BatchFileSides<'_>> = files
        .iter()
        .map(|f| BatchFileSides {
            sides: f.sides(),
            oids: SideObjectIds {
                base: Some(f.base_oid),
                current: include_current_oid.then_some(f.current_oid),
                other: Some(f.other_oid),
            },
        })
        .collect();
    let mut times = Vec::with_capacity(runs);
    let mut spawns = 0;
    for _ in 0..runs {
        parser.reset_spawns();
        let start = Instant::now();
        let outcomes = join_files_default(&batch, merger, parser).expect("batch join");
        times.push(start.elapsed());
        spawns = parser.spawns();
        assert_eq!(outcomes, expected, "batch parity mismatch");
    }
    (median_ms(times), spawns)
}

fn run_case(helper: &Path, count: usize) {
    const RUNS: usize = 3;
    let (files, merger) = build_fixture(count);

    let (baseline_ms, baseline_spawns, baseline_outcomes) =
        measure_baseline(helper, &files, &merger, RUNS);

    let mut cold_times = Vec::with_capacity(RUNS);
    let mut cold_spawns = 0;
    for _ in 0..RUNS {
        let cold_parser = CountingDirectParser::new(
            helper.to_path_buf(),
            Some(SharedBlobCache::new(DEFAULT_CACHE_BYTES)),
        );
        let (ms, spawns) =
            measure_batch(&files, &merger, &cold_parser, false, &baseline_outcomes, 1);
        cold_times.push(Duration::from_secs_f64(ms / 1000.0));
        cold_spawns = spawns;
    }
    let cold_ms = median_ms(cold_times);

    let warm_review_cache = warm_cache_with_index_tree(helper, &files, false);
    let warm_review_parser =
        CountingDirectParser::new(helper.to_path_buf(), Some(warm_review_cache));
    let (warm_review_ms, warm_review_spawns) = measure_batch(
        &files,
        &merger,
        &warm_review_parser,
        false,
        &baseline_outcomes,
        RUNS,
    );

    let warm_all_cache = warm_cache_with_index_tree(helper, &files, true);
    let warm_all_parser = CountingDirectParser::new(helper.to_path_buf(), Some(warm_all_cache));
    let (warm_all_ms, warm_all_spawns) = measure_batch(
        &files,
        &merger,
        &warm_all_parser,
        true,
        &baseline_outcomes,
        RUNS,
    );

    assert_eq!(baseline_spawns, count);
    assert_eq!(cold_spawns, 1);
    assert_eq!(warm_review_spawns, 1);
    assert_eq!(warm_all_spawns, 1);

    eprintln!(
        "BENCH files={count} | baseline={baseline_ms:.2}ms (spawns={baseline_spawns}) | \
         cold_batch={cold_ms:.2}ms (spawns={cold_spawns}) | \
         warm_review_batch={warm_review_ms:.2}ms (spawns={warm_review_spawns}) | \
         warm_all_git_batch={warm_all_ms:.2}ms (spawns={warm_all_spawns})",
    );
}

#[test]
#[ignore = "benchmark; run with cargo test -p ruvi-harnessd --release --locked --lib bench_join_50_and_200_rust_files -- --ignored --nocapture"]
fn bench_join_50_and_200_rust_files() {
    let helper = find_indexer_binary();
    run_case(&helper, 50);
    run_case(&helper, 200);
}
