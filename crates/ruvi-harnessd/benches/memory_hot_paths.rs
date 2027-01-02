//! Benchmark comparing baseline vs. optimized memory hot paths:
//! 1. Validating 16 notes across disjoint top-level symbol anchors in a
//!    500-file repository with 20 unrelated dirty Rust files.
//! 2. Serving 8 matched notes in `AgentNotes::search` (8 sequential `serve`
//!    locks + `sync_data` calls vs. 1 batched `serve_batch` lock + `sync_data`).
//!
//! ```text
//! cargo bench -p ruvi-harnessd --bench memory_hot_paths --locked
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use collective::memory::anchor::{Anchor, TaggedHash};
use collective::memory::provenance::Provenance;
use collective::memory::store::{Memory, NewNote};
use ruvi_harness_sandbox::CanaryRegistry;
use ruvi_harnessd::agent_memory_search::{AgentNotes, NotesTask, TextSource};
use ruvi_harnessd::agent_surgical_map::{MapFiles, MapQuery, MapSource};
use ruvi_harnessd::cartography::TreeSymbols;
use ruvi_harnessd::git_reader::ObjectId;
use ruvi_harnessd::project_memory::ProjectMemory;
use ruvi_harnessd::supervisor_surgical_map::slice_committed;
use serde_json::json;

const TOTAL_FILES: usize = 500;
const TOP_DIRS: usize = 20;
const FILES_PER_DIR: usize = TOTAL_FILES / TOP_DIRS;
const SYMBOLS_PER_FILE: usize = 12;
const DISJOINT_NOTES: usize = 16;
const UNRELATED_DIRTY_FILES: usize = 20;
const VALIDATION_ROUNDS: usize = 30;
const SERVED_NOTES: usize = 8;
const SERVE_ROUNDS: usize = 15;
const MICROS_PER_MILLI: f64 = 1000.0;
const HASH: &str = "sha256-ast1:5555555555555555555555555555555555555555555555555555555555555555";

#[derive(Default)]
struct MapCounts {
    cloned_files: AtomicUsize,
    dirty_reads: AtomicUsize,
}

/// Pre-fix behavior: `files_at` falls back to `MapQuery::default()` (the empty
/// prefix from `shared_start`), cloning every committed `FileSymbols` and
/// re-indexing every dirty Rust file.
struct BaselineMap {
    committed: Arc<TreeSymbols>,
    dirty_paths: Vec<String>,
    counts: Arc<MapCounts>,
}

impl std::fmt::Debug for BaselineMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BaselineMap")
    }
}

impl MapSource for BaselineMap {
    fn files(&self, query: MapQuery<'_>) -> Result<MapFiles, String> {
        let (mut files, skipped) = slice_committed(&self.committed, query);
        self.counts
            .cloned_files
            .fetch_add(files.len(), Ordering::Relaxed);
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

/// Post-fix behavior: `files_at` performs `BTreeMap::get` for only the
/// requested paths and overlays only dirty Rust files in that exact path set.
struct ExactMap {
    committed: Arc<TreeSymbols>,
    dirty_paths: Vec<String>,
    counts: Arc<MapCounts>,
}

impl std::fmt::Debug for ExactMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ExactMap")
    }
}

impl MapSource for ExactMap {
    fn files(&self, query: MapQuery<'_>) -> Result<MapFiles, String> {
        let (files, skipped) = slice_committed(&self.committed, query);
        self.counts
            .cloned_files
            .fetch_add(files.len(), Ordering::Relaxed);
        Ok(MapFiles {
            files: files.into_values().collect(),
            unindexed: skipped.len(),
        })
    }

    fn files_at(&self, paths: &[&str]) -> Result<Vec<FileSymbols>, String> {
        let wanted: BTreeSet<&str> = paths.iter().copied().collect();
        let mut files = BTreeMap::new();
        for &path in &wanted {
            if let Some(symbols) = self.committed.files.get(path) {
                files.insert(path.to_owned(), symbols.clone());
            }
        }
        self.counts
            .cloned_files
            .fetch_add(files.len(), Ordering::Relaxed);
        for path in self
            .dirty_paths
            .iter()
            .filter(|p| wanted.contains(p.as_str()))
        {
            self.counts.dirty_reads.fetch_add(1, Ordering::Relaxed);
            files.remove(path);
            let file = FileSymbols::new(path.clone(), sample_symbols(SYMBOLS_PER_FILE))
                .map_err(|e| e.to_string())?;
            files.insert(path.clone(), file);
        }
        Ok(files.into_values().collect())
    }
}

#[derive(Debug)]
struct NoTexts;

impl TextSource for NoTexts {
    fn texts(&self, _paths: &[&str]) -> Vec<Result<(String, String), String>> {
        Vec::new()
    }
}

fn main() -> ExitCode {
    bench_validation();
    bench_serve();
    ExitCode::SUCCESS
}

fn bench_validation() {
    let committed = Arc::new(build_tree());
    let dirty_paths: Vec<String> = (0..UNRELATED_DIRTY_FILES)
        .map(|i| format!("dir_19/src/mod_{i:03}.rs"))
        .collect();
    let note_paths: Vec<String> = (0..DISJOINT_NOTES)
        .map(|i| format!("dir_{i:02}/src/mod_000.rs"))
        .collect();

    let base_tmp = tempfile::tempdir().expect("tempdir");
    let opt_tmp = tempfile::tempdir().expect("tempdir");
    let base_mem = seed_memory(base_tmp.path(), &note_paths);
    let opt_mem = seed_memory(opt_tmp.path(), &note_paths);

    let base_counts = Arc::new(MapCounts::default());
    let opt_counts = Arc::new(MapCounts::default());

    let base_notes = AgentNotes::new(
        Arc::new(ProjectMemory::holding(base_mem)),
        Box::new(BaselineMap {
            committed: Arc::clone(&committed),
            dirty_paths: dirty_paths.clone(),
            counts: Arc::clone(&base_counts),
        }),
        Box::new(NoTexts),
        "bench".to_owned(),
    );
    let opt_notes = AgentNotes::new(
        Arc::new(ProjectMemory::holding(opt_mem)),
        Box::new(ExactMap {
            committed,
            dirty_paths,
            counts: Arc::clone(&opt_counts),
        }),
        Box::new(NoTexts),
        "bench".to_owned(),
    );

    let prompt = note_paths.join(" ");
    let mut base_samples = Vec::with_capacity(VALIDATION_ROUNDS);
    let mut opt_samples = Vec::with_capacity(VALIDATION_ROUNDS);
    for round in 0..VALIDATION_ROUNDS {
        base_notes.begin();
        let t0 = Instant::now();
        let base_out = base_notes.before(Some(bench_task()), prompt.clone());
        base_samples.push(t0.elapsed());

        opt_notes.begin();
        let t1 = Instant::now();
        let opt_out = opt_notes.before(Some(bench_task()), prompt.clone());
        opt_samples.push(t1.elapsed());

        if round == 0 {
            assert_eq!(base_out, opt_out, "validation output must match");
        }
    }

    let base_p50 = percentile(&mut base_samples, 0.50);
    let opt_p50 = percentile(&mut opt_samples, 0.50);
    println!(
        "validation ({DISJOINT_NOTES} disjoint notes, {TOTAL_FILES} files, {UNRELATED_DIRTY_FILES} unrelated dirty files, {VALIDATION_ROUNDS} rounds):"
    );
    println!(
        "  baseline  p50={} (cloned_files={}, dirty_reads={})",
        millis(base_p50),
        base_counts.cloned_files.load(Ordering::Relaxed),
        base_counts.dirty_reads.load(Ordering::Relaxed),
    );
    println!(
        "  optimized p50={} (cloned_files={}, dirty_reads={}) [{:.1}x faster]",
        millis(opt_p50),
        opt_counts.cloned_files.load(Ordering::Relaxed),
        opt_counts.dirty_reads.load(Ordering::Relaxed),
        ratio_duration(base_p50, opt_p50),
    );
}

fn bench_serve() {
    let committed = Arc::new(build_tree());
    let note_paths: Vec<String> = (0..SERVED_NOTES)
        .map(|i| format!("dir_{i:02}/src/mod_000.rs"))
        .collect();

    let mut base_samples = Vec::with_capacity(SERVE_ROUNDS);
    let mut opt_samples = Vec::with_capacity(SERVE_ROUNDS);

    for _ in 0..SERVE_ROUNDS {
        let base_tmp = tempfile::tempdir().expect("tempdir");
        let base_mem = Arc::new(ProjectMemory::holding(seed_memory(
            base_tmp.path(),
            &note_paths,
        )));
        let ids: Vec<String> = base_mem
            .with(|m| Ok(m.notes().map(|n| n.frontmatter.id.clone()).collect()))
            .expect("ids");
        let t0 = Instant::now();
        for id in &ids {
            base_mem.with(|m| m.serve(1_000_000, id, "bench-task"));
        }
        base_samples.push(t0.elapsed());

        let opt_tmp = tempfile::tempdir().expect("tempdir");
        let opt_mem = Arc::new(ProjectMemory::holding(seed_memory(
            opt_tmp.path(),
            &note_paths,
        )));
        let notes = AgentNotes::new(
            Arc::clone(&opt_mem),
            Box::new(ExactMap {
                committed: Arc::clone(&committed),
                dirty_paths: Vec::new(),
                counts: Arc::new(MapCounts::default()),
            }),
            Box::new(NoTexts),
            "bench".to_owned(),
        );
        let _ = notes.before(Some(bench_task()), "start".to_owned());
        let t1 = Instant::now();
        let answer = notes.search(&json!({ "query": "widget" })).expect("search");
        opt_samples.push(t1.elapsed());
        assert!(answer.contains("Widget note 0"), "{answer}");
    }

    let base_p50 = percentile(&mut base_samples, 0.50);
    let opt_p50 = percentile(&mut opt_samples, 0.50);
    println!("serving {SERVED_NOTES} notes ({SERVE_ROUNDS} rounds, real fdatasync):");
    println!(
        "  baseline  (8x lock + serve):        p50={} (8 sync_data/round)",
        millis(base_p50),
    );
    println!(
        "  optimized (search + serve_batch):   p50={} (1 sync_data/round) [{:.1}x faster]",
        millis(opt_p50),
        ratio_duration(base_p50, opt_p50),
    );
}

fn bench_task() -> NotesTask {
    NotesTask {
        id: "bench-task".to_owned(),
        secrets: Arc::new(CanaryRegistry::new()),
    }
}

fn seed_memory(dir: &std::path::Path, paths: &[String]) -> Memory {
    let mut mem = Memory::open(dir).expect("open memory");
    let hash = TaggedHash::parse(HASH).expect("hash");
    for (i, path) in paths.iter().enumerate() {
        mem.add(
            0,
            NewNote {
                title: format!("Widget note {i} for {path}"),
                body: format!("Short body {i}.\n"),
                task: None,
                provenance: Provenance::Derived {
                    what: "bench".to_owned(),
                },
                anchors: vec![Anchor::Symbol {
                    path: path.clone(),
                    qualname: "Service::handle_0".to_owned(),
                    symbol_kind: "method".to_owned(),
                    hash: hash.clone(),
                }],
                evidence: None,
            },
        )
        .expect("add note");
    }
    mem
}

fn build_tree() -> TreeSymbols {
    let mut files = BTreeMap::new();
    for d in 0..TOP_DIRS {
        for f in 0..FILES_PER_DIR {
            let path = format!("dir_{d:02}/src/mod_{f:03}.rs");
            let file = FileSymbols::new(path.clone(), sample_symbols(SYMBOLS_PER_FILE))
                .expect("file symbols");
            files.insert(path, file);
        }
    }
    TreeSymbols {
        tree: ObjectId::parse(&"bb".repeat(20)).expect("tree"),
        files,
        skipped: BTreeSet::new(),
        retryable: false,
    }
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

fn percentile(samples: &mut [Duration], p: f64) -> Duration {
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
    let index = (last as f64 * p).ceil() as usize;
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
