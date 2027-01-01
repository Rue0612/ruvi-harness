//! Multi-page and prefix-filtered `repo_map` benchmark comparing the baseline
//! (full-tree re-index + `FileRefs` clones + unfiltered dirty reads on every
//! page) against the cached symbols-only tree + `BTreeMap::range` + scoped
//! dirty-file overlay path.
//!
//! ```text
//! cargo bench -p ruvi-harnessd --bench repo_map
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use collective::cartography::refs::{FileRefs, Import, SymbolRef};
use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use collective::memory::anchor::TaggedHash;
use ruvi_harnessd::agent_surgical_map::{MapFiles, MapQuery, MapSource, SurgicalMap};
use ruvi_harnessd::cartography::{DEFAULT_TREE_CACHE_BYTES, SharedTreeSymbolCache, TreeSymbols};
use ruvi_harnessd::git_reader::ObjectId;
use ruvi_harnessd::supervisor_surgical_map::slice_committed;
use serde_json::json;

/// `docs/cartography-design.md` §6 incremental p99 target.
const PAGE_P99_TARGET: Duration = Duration::from_millis(10);
/// Number of crates in the synthetic workspace.
const CRATES: usize = 8;
/// Rust files per crate (400 files total).
const FILES_PER_CRATE: usize = 50;
/// Symbols per Rust file.
const SYMBOLS_PER_FILE: usize = 12;
/// Dirty Rust files outside the queried prefix.
const DIRTY_FILES_OUTSIDE_PREFIX: usize = 20;
/// Repeated walks to gather a stable p99 distribution.
const WALK_ROUNDS: usize = 10;
/// Percentile reported.
const PERCENTILE: f64 = 0.99;
/// Microseconds per millisecond.
const MICROS_PER_MILLI: f64 = 1000.0;
/// Prefix of the next-page trailer line.
const NEXT_PAGE_PREFIX: &str = "next page: repo_map after=";
/// Valid `sha256-ast1` hash for synthetic symbols.
const HASH: &str = "sha256-ast1:5555555555555555555555555555555555555555555555555555555555555555";

#[derive(Clone)]
struct FullBlobEntry {
    path: String,
    symbols: Vec<SymbolRecord>,
    refs: FileRefs,
}

#[derive(Default)]
struct WorkCounts {
    reader_opens: AtomicUsize,
    ls_tree_calls: AtomicUsize,
    manifest_reads: AtomicUsize,
    refs_clones: AtomicUsize,
    dirty_reads: AtomicUsize,
}

/// Simulates the pre-fix `WorktreeMap`: every call opens a reader, lists the
/// tree, reads manifests, clones `FileRefs` for every file, and reads every
/// dirty file regardless of `path_prefix` or `after`.
struct BaselineSource {
    blobs: Vec<FullBlobEntry>,
    dirty_paths: Vec<String>,
    counts: Arc<WorkCounts>,
}

impl std::fmt::Debug for BaselineSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BaselineSource")
    }
}

impl MapSource for BaselineSource {
    fn files(&self, _query: MapQuery<'_>) -> Result<MapFiles, String> {
        self.counts.reader_opens.fetch_add(1, Ordering::Relaxed);
        self.counts.ls_tree_calls.fetch_add(1, Ordering::Relaxed);
        self.counts
            .manifest_reads
            .fetch_add(CRATES, Ordering::Relaxed);
        let mut files = BTreeMap::new();
        for entry in &self.blobs {
            let _dropped_refs = std::hint::black_box(entry.refs.clone());
            self.counts.refs_clones.fetch_add(1, Ordering::Relaxed);
            let file = FileSymbols::new(entry.path.clone(), entry.symbols.clone())
                .map_err(|e| e.to_string())?;
            files.insert(entry.path.clone(), file);
        }
        for path in &self.dirty_paths {
            self.counts.dirty_reads.fetch_add(1, Ordering::Relaxed);
            files.remove(path);
            let file = FileSymbols::new(path.clone(), sample_symbols(SYMBOLS_PER_FILE))
                .map_err(|e| e.to_string())?;
            files.insert(path.clone(), file);
        }
        Ok(MapFiles {
            files: files.into_values().collect(),
            unindexed: 0,
        })
    }
}

/// Exercises the post-fix path: caches symbols-only `TreeSymbols` once per
/// commit/tree, slices with `BTreeMap::range`, and overlays only dirty files
/// matching `query`.
struct CachedSource {
    commit: ObjectId,
    tree: ObjectId,
    blobs: Vec<FullBlobEntry>,
    dirty_paths: Vec<String>,
    cache: SharedTreeSymbolCache,
    counts: Arc<WorkCounts>,
}

impl std::fmt::Debug for CachedSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CachedSource")
    }
}

impl CachedSource {
    fn committed(&self) -> Result<Arc<TreeSymbols>, String> {
        if let Some(hit) = self.cache.get_by_commit(&self.commit) {
            return Ok(hit);
        }
        self.counts.reader_opens.fetch_add(1, Ordering::Relaxed);
        self.counts.ls_tree_calls.fetch_add(1, Ordering::Relaxed);
        let mut files = BTreeMap::new();
        for entry in &self.blobs {
            let file = FileSymbols::new(entry.path.clone(), entry.symbols.clone())
                .map_err(|e| e.to_string())?;
            files.insert(entry.path.clone(), file);
        }
        Ok(self.cache.insert(
            Some(self.commit),
            TreeSymbols {
                tree: self.tree,
                files,
                skipped: BTreeSet::new(),
                retryable: false,
            },
        ))
    }
}

impl MapSource for CachedSource {
    fn files(&self, query: MapQuery<'_>) -> Result<MapFiles, String> {
        let committed = self.committed()?;
        let (mut files, skipped) = slice_committed(&committed, query);
        for path in self.dirty_paths.iter().filter(|p| query.matches(p)) {
            self.counts.dirty_reads.fetch_add(1, Ordering::Relaxed);
            files.remove(path);
            let file = FileSymbols::new(path.clone(), sample_symbols(SYMBOLS_PER_FILE))
                .map_err(|e| e.to_string())?;
            files.insert(path.clone(), file);
        }
        Ok(MapFiles {
            files: files.into_values().collect(),
            unindexed: skipped.len(),
        })
    }
}

fn main() -> ExitCode {
    let blobs = build_repo_blobs();
    let dirty_paths: Vec<String> = (0..DIRTY_FILES_OUTSIDE_PREFIX)
        .map(|i| format!("crates/crate_7/src/mod_{i:03}.rs"))
        .collect();
    println!(
        "synthetic repository: {} crates, {} Rust files, {} symbols/file, {} dirty files in crate_7",
        CRATES,
        blobs.len(),
        SYMBOLS_PER_FILE,
        dirty_paths.len()
    );

    let baseline_counts = Arc::new(WorkCounts::default());
    let baseline_map = SurgicalMap::new(Box::new(BaselineSource {
        blobs: blobs.clone(),
        dirty_paths: dirty_paths.clone(),
        counts: Arc::clone(&baseline_counts),
    }));

    let cached_counts = Arc::new(WorkCounts::default());
    let cached_map = SurgicalMap::new(Box::new(CachedSource {
        commit: ObjectId::parse(&"aa".repeat(20)).expect("commit"),
        tree: ObjectId::parse(&"bb".repeat(20)).expect("tree"),
        blobs,
        dirty_paths,
        cache: SharedTreeSymbolCache::new(DEFAULT_TREE_CACHE_BYTES),
        counts: Arc::clone(&cached_counts),
    }));

    let (base_pages, base_samples) = walk_all_pages(&baseline_map, None);
    let (cached_pages, cached_samples) = walk_all_pages(&cached_map, None);
    assert_eq!(
        base_pages, cached_pages,
        "paginated output must match byte-for-byte"
    );

    let (base_prefix_pages, base_prefix_samples) =
        walk_all_pages(&baseline_map, Some("crates/crate_0/"));
    let (cached_prefix_pages, cached_prefix_samples) =
        walk_all_pages(&cached_map, Some("crates/crate_0/"));
    assert_eq!(
        base_prefix_pages, cached_prefix_pages,
        "prefix output must match byte-for-byte"
    );

    let base_p99 = percentile(base_samples);
    let cached_p99 = percentile(cached_samples);
    let speedup = ratio_duration(base_p99, cached_p99);
    let base_prefix_p99 = percentile(base_prefix_samples);
    let cached_prefix_p99 = percentile(cached_prefix_samples);
    let prefix_speedup = ratio_duration(base_prefix_p99, cached_prefix_p99);

    println!(
        "full multi-page walk ({} pages x {WALK_ROUNDS} rounds):",
        base_pages.len()
    );
    println!(
        "  baseline p99/page: {} (opens={}, ls-tree={}, manifests={}, refs_clones={}, dirty_reads={})",
        millis(base_p99),
        baseline_counts.reader_opens.load(Ordering::Relaxed),
        baseline_counts.ls_tree_calls.load(Ordering::Relaxed),
        baseline_counts.manifest_reads.load(Ordering::Relaxed),
        baseline_counts.refs_clones.load(Ordering::Relaxed),
        baseline_counts.dirty_reads.load(Ordering::Relaxed),
    );
    println!(
        "  cached   p99/page: {} (opens={}, ls-tree={}, manifests={}, refs_clones={}, dirty_reads={}) [{speedup:.1}x faster]",
        millis(cached_p99),
        cached_counts.reader_opens.load(Ordering::Relaxed),
        cached_counts.ls_tree_calls.load(Ordering::Relaxed),
        cached_counts.manifest_reads.load(Ordering::Relaxed),
        cached_counts.refs_clones.load(Ordering::Relaxed),
        cached_counts.dirty_reads.load(Ordering::Relaxed),
    );
    println!(
        "prefix-scoped walk (`crates/crate_0/`, {} pages x {WALK_ROUNDS} rounds):",
        base_prefix_pages.len()
    );
    println!(
        "  baseline p99/page: {} vs cached p99/page: {} [{prefix_speedup:.1}x faster]",
        millis(base_prefix_p99),
        millis(cached_prefix_p99),
    );

    if cached_p99 <= PAGE_P99_TARGET {
        println!(
            "target check: ok ({} <= {})",
            millis(cached_p99),
            millis(PAGE_P99_TARGET)
        );
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "target check: MISSED ({} > {})",
            millis(cached_p99),
            millis(PAGE_P99_TARGET)
        );
        ExitCode::FAILURE
    }
}

fn walk_all_pages(map: &SurgicalMap, prefix: Option<&str>) -> (Vec<String>, Vec<Duration>) {
    let mut first_round_pages = Vec::new();
    let mut samples = Vec::new();
    for round in 0..WALK_ROUNDS {
        let mut after: Option<String> = None;
        loop {
            let mut args = json!({});
            if let Some(p) = prefix {
                args["path_prefix"] = json!(p);
            }
            if let Some(a) = &after {
                args["after"] = json!(a);
            }
            let start = Instant::now();
            let text = map.repo_map(&args).expect("repo_map");
            samples.push(start.elapsed());
            after = text
                .lines()
                .find_map(|line| line.strip_prefix(NEXT_PAGE_PREFIX))
                .map(str::to_owned);
            if round == 0 {
                first_round_pages.push(text);
            }
            if after.is_none() {
                break;
            }
        }
    }
    (first_round_pages, samples)
}

fn build_repo_blobs() -> Vec<FullBlobEntry> {
    let mut blobs = Vec::with_capacity(CRATES * FILES_PER_CRATE);
    for c in 0..CRATES {
        for f in 0..FILES_PER_CRATE {
            blobs.push(FullBlobEntry {
                path: format!("crates/crate_{c}/src/mod_{f:03}.rs"),
                symbols: sample_symbols(SYMBOLS_PER_FILE),
                refs: sample_refs(),
            });
        }
    }
    blobs
}

fn sample_symbols(count: usize) -> Vec<SymbolRecord> {
    let hash = TaggedHash::parse(HASH).expect("hash");
    (0..count)
        .map(|i| {
            let start = u32::try_from(i * 10 + 1).expect("line");
            SymbolRecord {
                qualname: format!("Service::handle_{i}"),
                kind: SymbolKind::Method,
                hash: hash.clone(),
                lines: LineSpan {
                    start,
                    end: start + 8,
                },
            }
        })
        .collect()
}

fn sample_refs() -> FileRefs {
    let mut refs = FileRefs::default();
    for i in 0..20 {
        refs.refs.push(SymbolRef {
            from: 0,
            path: vec!["crate".to_owned(), format!("dep_{i}"), "call".to_owned()],
            kind: collective::cartography::refs::RefKind::Calls,
            on: None,
        });
    }
    for i in 0..5 {
        refs.imports.push(Import {
            scope: String::new(),
            alias: format!("Item{i}"),
            path: vec!["crate".to_owned(), "model".to_owned(), format!("Item{i}")],
        });
    }
    refs
}

fn percentile(mut samples: Vec<Duration>) -> Duration {
    samples.sort_unstable();
    let Some(last) = samples.len().checked_sub(1) else {
        return Duration::ZERO;
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "an index into a sample list, far below 2^52"
    )]
    let index = (last as f64 * PERCENTILE).ceil() as usize;
    samples[index.min(last)]
}

#[expect(clippy::cast_precision_loss, reason = "durations far below 2^52 us")]
fn millis(duration: Duration) -> String {
    format!("{:.3} ms", duration.as_micros() as f64 / MICROS_PER_MILLI)
}

#[expect(clippy::cast_precision_loss, reason = "durations far below 2^52 ns")]
fn ratio_duration(numerator: Duration, denominator: Duration) -> f64 {
    numerator.as_nanos() as f64 / denominator.as_nanos().max(1) as f64
}
