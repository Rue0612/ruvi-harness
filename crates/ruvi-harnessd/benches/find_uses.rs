//! Synthetic 400-file workspace benchmark comparing repeated `find_uses` calls
//! before caching (cloning every committed file and rebuilding `SymbolGraph` on
//! every call) against committed `SharedTreeLinksCache` + `CommittedLinks` and
//! dirty worktree graph memoization.
//!
//! ```text
//! cargo bench -p ruvi-harnessd --bench find_uses
//! ```

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use collective::cartography::ast1::Ast1Hasher;
use collective::cartography::graph::{FileInput, SymbolGraph};
use collective::cartography::names::CrateNames;
use collective::cartography::refs::{FileRefs, RefKind, SymbolRef};
use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use ruvi_harnessd::agent_find_uses::{FindUses, ProjectUses, UsesSource};
use ruvi_harnessd::cartography::{
    BuildCode, CommittedLinks, DEFAULT_LINKS_CACHE_BYTES, FileIndex, SharedTreeLinksCache,
    TreeIndex,
};
use ruvi_harnessd::git_reader::{ObjectId, Skipped};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Number of crates in the synthetic workspace.
const CRATES: usize = 8;
/// Rust files per crate (400 files total).
const FILES_PER_CRATE: usize = 50;
/// Regular functions per file (plus 1 test function per file).
const FUNS_PER_FILE: usize = 10;
/// Number of dirty files in the dirty worktree scenario.
const DIRTY_FILES: usize = 4;
/// Iterations per timing measurement.
const ROUNDS: usize = 25;
const MICROS_PER_MILLI: f64 = 1000.0;

#[derive(Clone)]
struct SyntheticWorkspace {
    commit: ObjectId,
    tree: TreeIndex,
    dirty_overlay: Vec<(String, String, FileIndex)>,
}

/// Baseline: clones all committed `FileIndex` entries and rebuilds
/// `SymbolGraph::build_with_crates` on every `find_uses` call.
#[derive(Debug)]
struct UncachedSource {
    tree: TreeIndex,
    dirty: Vec<(String, FileIndex)>,
}

impl UsesSource for UncachedSource {
    fn uses(&self) -> Result<ProjectUses, String> {
        let mut files = self.tree.files.clone();
        for (path, file) in &self.dirty {
            files.insert(path.clone(), file.clone());
        }
        let inputs: Vec<FileInput<'_>> = files
            .values()
            .filter_map(|file| match file {
                FileIndex::Symbols { symbols, refs } => Some((symbols, refs)),
                FileIndex::Skipped(_) => None,
            })
            .collect();
        Ok(ProjectUses {
            graph: Arc::new(SymbolGraph::build_with_crates(&inputs, &self.tree.crates)),
            unindexed: 0,
        })
    }
}

/// Cached clean path: reuses `CommittedLinks` and its `OnceLock<Arc<SymbolGraph>>`.
#[derive(Debug)]
struct CachedCleanSource {
    commit: ObjectId,
    cache: SharedTreeLinksCache,
}

impl UsesSource for CachedCleanSource {
    fn uses(&self) -> Result<ProjectUses, String> {
        let committed = self
            .cache
            .get_by_commit(&self.commit)
            .ok_or_else(|| "missing cached tree".to_owned())?;
        Ok(ProjectUses {
            graph: committed.graph(),
            unindexed: committed.unindexed,
        })
    }
}

type DirtySig = Vec<(String, [u8; 32])>;

/// Cached dirty path: hashes unchanged dirty file contents and returns the
/// memoized `Arc<SymbolGraph>` on hit.
#[derive(Debug)]
struct CachedDirtySource {
    commit: ObjectId,
    cache: SharedTreeLinksCache,
    dirty: Vec<(String, String, FileIndex)>,
    memo: Mutex<Option<(DirtySig, ProjectUses)>>,
}

impl UsesSource for CachedDirtySource {
    fn uses(&self) -> Result<ProjectUses, String> {
        let mut sig: Vec<(String, [u8; 32])> = self
            .dirty
            .iter()
            .map(|(path, text, _)| (path.clone(), Sha256::digest(text.as_bytes()).into()))
            .collect();
        sig.sort_by(|a, b| a.0.cmp(&b.0));

        if let Some(cached) = self
            .memo
            .lock()
            .expect("memo lock")
            .as_ref()
            .filter(|(k, _)| *k == sig)
            .map(|(_, uses)| uses.clone())
        {
            return Ok(cached);
        }

        let committed = self
            .cache
            .get_by_commit(&self.commit)
            .ok_or_else(|| "missing cached tree".to_owned())?;
        let dirty_map: BTreeMap<&str, &FileIndex> =
            self.dirty.iter().map(|(p, _, f)| (p.as_str(), f)).collect();
        let mut inputs: Vec<FileInput<'_>> =
            Vec::with_capacity(committed.index.files.len() + dirty_map.len());
        for (path, file) in &committed.index.files {
            if dirty_map.contains_key(path.as_str()) {
                continue;
            }
            if let FileIndex::Symbols { symbols, refs } = file {
                inputs.push((symbols, refs));
            }
        }
        for file in dirty_map.values() {
            if let FileIndex::Symbols { symbols, refs } = file {
                inputs.push((symbols, refs));
            }
        }
        let uses = ProjectUses {
            graph: Arc::new(SymbolGraph::build_with_crates(
                &inputs,
                &committed.index.crates,
            )),
            unindexed: 0,
        };
        *self.memo.lock().expect("memo lock") = Some((sig, uses.clone()));
        Ok(uses)
    }
}

fn main() -> ExitCode {
    let ws = build_workspace();
    let query = json!({
        "path": "crates/crate_0/src/mod_000.rs",
        "qualname": "fn_0_0_5"
    });

    let cache = SharedTreeLinksCache::new(DEFAULT_LINKS_CACHE_BYTES);
    let committed = cache.insert(Some(ws.commit), CommittedLinks::from_tree(ws.tree.clone()));
    let graph = committed.graph();
    println!(
        "synthetic workspace: {} files, {} symbols, {} edges",
        graph.files().len(),
        graph.nodes().count(),
        graph.edges().len(),
    );

    bench_clean(&ws, &cache, &query);
    bench_dirty(&ws, &cache, &query);

    ExitCode::SUCCESS
}

fn bench_clean(ws: &SyntheticWorkspace, cache: &SharedTreeLinksCache, query: &Value) {
    let uncached = FindUses::new(Box::new(UncachedSource {
        tree: ws.tree.clone(),
        dirty: Vec::new(),
    }));
    let cached = FindUses::new(Box::new(CachedCleanSource {
        commit: ws.commit,
        cache: cache.clone(),
    }));

    let expected = uncached.answer(query).expect("uncached clean answer");
    let actual = cached.answer(query).expect("cached clean answer");
    assert_eq!(actual, expected);

    let before = measure(ROUNDS, || {
        std::hint::black_box(uncached.answer(query).expect("uncached clean"));
    });
    let after = measure(ROUNDS, || {
        std::hint::black_box(cached.answer(query).expect("cached clean"));
    });
    report("find_uses (clean worktree, warm)", before, after);
}

fn bench_dirty(ws: &SyntheticWorkspace, cache: &SharedTreeLinksCache, query: &Value) {
    let uncached = FindUses::new(Box::new(UncachedSource {
        tree: ws.tree.clone(),
        dirty: ws
            .dirty_overlay
            .iter()
            .map(|(p, _, f)| (p.clone(), f.clone()))
            .collect(),
    }));
    let cached = FindUses::new(Box::new(CachedDirtySource {
        commit: ws.commit,
        cache: cache.clone(),
        dirty: ws.dirty_overlay.clone(),
        memo: Mutex::new(None),
    }));

    let expected = uncached.answer(query).expect("uncached dirty answer");
    // Prime the dirty cache on the first call, then verify parity.
    let actual = cached.answer(query).expect("cached dirty answer");
    assert_eq!(actual, expected);

    let before = measure(ROUNDS, || {
        std::hint::black_box(uncached.answer(query).expect("uncached dirty"));
    });
    let after = measure(ROUNDS, || {
        std::hint::black_box(cached.answer(query).expect("cached dirty"));
    });
    report("find_uses (dirty worktree, unchanged edits)", before, after);
}

fn build_workspace() -> SyntheticWorkspace {
    let mut files = BTreeMap::new();
    let mut crates = CrateNames::new();
    for c in 0..CRATES {
        crates.insert(format!("crates/crate_{c}"), format!("crate_{c}"));
        for f in 0..FILES_PER_CRATE {
            let path = format!("crates/crate_{c}/src/mod_{f:03}.rs");
            files.insert(path.clone(), build_file_index(&path, c, f, "same"));
        }
    }
    let dirty_overlay = (0..DIRTY_FILES)
        .map(|f| {
            let path = format!("crates/crate_0/src/mod_{f:03}.rs");
            let text = format!("// dirty edit {f}\npub fn fn_0_{f}_0() {{}}\n");
            let file = build_file_index(&path, 0, f, "dirty");
            (path, text, file)
        })
        .collect();
    SyntheticWorkspace {
        commit: oid(1),
        tree: TreeIndex {
            tree: oid(2),
            files,
            crates,
            build_code: BuildCode::default(),
            other_files: CRATES,
            skipped: Skipped::default(),
        },
        dirty_overlay,
    }
}

fn build_file_index(path: &str, c: usize, f: usize, tag: &str) -> FileIndex {
    let mut records = Vec::with_capacity(FUNS_PER_FILE + 1);
    let mut refs = Vec::new();
    for s in 0..FUNS_PER_FILE {
        records.push(make_symbol(&format!("fn_{c}_{f}_{s}"), tag, s));
        let from = u32::try_from(s).expect("symbol index");
        if s > 0 {
            refs.push(SymbolRef {
                from,
                kind: RefKind::Calls,
                path: vec![format!("fn_{c}_{f}_{}", s - 1)],
                on: None,
            });
        }
        if s + 2 < FUNS_PER_FILE {
            refs.push(SymbolRef {
                from,
                kind: RefKind::ReferencesType,
                path: vec![format!("fn_{c}_{f}_{}", s + 2)],
                on: None,
            });
        }
    }
    records.push(make_symbol(
        &format!("tests::t_{c}_{f}"),
        "test",
        FUNS_PER_FILE,
    ));
    refs.push(SymbolRef {
        from: u32::try_from(FUNS_PER_FILE).expect("test index"),
        kind: RefKind::Calls,
        path: vec![format!("fn_{c}_{f}_{}", FUNS_PER_FILE - 1)],
        on: None,
    });
    refs.sort();
    FileIndex::Symbols {
        symbols: FileSymbols::new(path.to_owned(), records).expect("symbols"),
        refs: FileRefs {
            refs,
            imports: Vec::new(),
            written: Vec::new(),
        },
    }
}

fn make_symbol(name: &str, body: &str, idx: usize) -> SymbolRecord {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(body).expect("hash ident");
    let start = u32::try_from(idx * 5 + 1).expect("line");
    SymbolRecord {
        qualname: name.to_owned(),
        kind: SymbolKind::Fn,
        hash: hasher.finish().expect("finish"),
        lines: LineSpan {
            start,
            end: start + 3,
        },
    }
}

fn oid(n: u8) -> ObjectId {
    ObjectId::parse(&format!("{n:02x}").repeat(20)).expect("oid")
}

fn measure(rounds: usize, mut f: impl FnMut()) -> Duration {
    let mut samples: Vec<Duration> = (0..rounds)
        .map(|_| {
            let start = Instant::now();
            f();
            start.elapsed()
        })
        .collect();
    samples.sort_unstable();
    samples[samples.len() / 2]
}

fn report(name: &str, before: Duration, after: Duration) {
    let speedup = ratio_duration(before, after);
    println!(
        "{name}: baseline {} -> cached {} [{speedup:.1}x faster]",
        millis(before),
        millis(after),
    );
}

#[expect(clippy::cast_precision_loss, reason = "durations far below 2^52 us")]
fn millis(duration: Duration) -> String {
    format!("{:.3} ms", duration.as_micros() as f64 / MICROS_PER_MILLI)
}

#[expect(clippy::cast_precision_loss, reason = "durations far below 2^52 ns")]
fn ratio_duration(numerator: Duration, denominator: Duration) -> f64 {
    numerator.as_nanos() as f64 / denominator.as_nanos().max(1) as f64
}
