//! Unit tests for two-phase batch joining, `SharedBlobCache` reuse, chunking,
//! and crash isolation.

use std::cell::Cell;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use collective::cartography::ast1::Ast1Hasher;
use collective::cartography::refs::FileRefs;
use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use collective::cartography::wire::{self, BlobResult, Hello};

use super::indexer::parse_blobs_with_launcher;
use super::{
    BatchFileSides, BlobInput, FileSides, HoldReason, JoinError, JoinOutcome, JoinSide,
    LineMergeOutcome, LineMerger, MarkedSymbol, SideObjectIds, SymbolHoldReason, SymbolParser,
    join_file, join_files, join_files_default,
};
use crate::cartography::{
    BlobIndex, BlobKey, DEFAULT_CACHE_BYTES, MAX_BATCH_BYTES, SharedBlobCache,
};
use crate::git_reader::ObjectId;

fn oid(n: u8) -> ObjectId {
    let hex = format!("{n:02x}").repeat(20);
    ObjectId::parse(&hex).expect("valid object id")
}

fn ast_hash(tag: &str) -> collective::memory::anchor::TaggedHash {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(tag).unwrap();
    hasher.finish().unwrap()
}

fn sym(qualname: &str, kind: SymbolKind, tag: &str) -> SymbolRecord {
    SymbolRecord {
        qualname: qualname.to_owned(),
        kind,
        hash: ast_hash(tag),
        lines: LineSpan { start: 1, end: 1 },
    }
}

type MergeKey = (Vec<u8>, Vec<u8>, Vec<u8>);

/// Merger keyed by `(base, current, other)` so mixed batches can exercise
/// clean merges, conflicts, and oversized outputs in one call.
struct TableMerger {
    outcomes: HashMap<MergeKey, LineMergeOutcome>,
}

impl TableMerger {
    fn new() -> Self {
        Self {
            outcomes: HashMap::new(),
        }
    }

    fn insert(mut self, base: &str, cur: &str, oth: &str, outcome: LineMergeOutcome) -> Self {
        self.outcomes.insert(
            (
                base.as_bytes().to_vec(),
                cur.as_bytes().to_vec(),
                oth.as_bytes().to_vec(),
            ),
            outcome,
        );
        self
    }
}

impl LineMerger for TableMerger {
    fn merge_3way(
        &self,
        base: &[u8],
        current: &[u8],
        other: &[u8],
    ) -> Result<LineMergeOutcome, JoinError> {
        Ok(self
            .outcomes
            .get(&(base.to_vec(), current.to_vec(), other.to_vec()))
            .cloned()
            .unwrap_or(LineMergeOutcome::Conflict))
    }
}

struct CountingMapParser {
    entries: HashMap<Vec<u8>, Option<Vec<SymbolRecord>>>,
    batch_calls: Cell<usize>,
    blobs_parsed: Cell<usize>,
}

impl CountingMapParser {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            batch_calls: Cell::new(0),
            blobs_parsed: Cell::new(0),
        }
    }

    fn with_symbols(mut self, text: &str, records: Vec<SymbolRecord>) -> Self {
        self.entries.insert(text.as_bytes().to_vec(), Some(records));
        self
    }

    fn with_parse_failure(mut self, text: &str) -> Self {
        self.entries.insert(text.as_bytes().to_vec(), None);
        self
    }
}

impl SymbolParser for CountingMapParser {
    fn parse_rust_file(&self, path: &str, bytes: &[u8]) -> Result<Option<FileSymbols>, JoinError> {
        self.blobs_parsed.set(self.blobs_parsed.get() + 1);
        match self.entries.get(bytes) {
            Some(Some(records)) => Ok(Some(
                FileSymbols::new(path.to_owned(), records.clone()).unwrap(),
            )),
            Some(None) | None => Ok(None),
        }
    }

    fn parse_blobs(&self, blobs: &[BlobInput<'_>]) -> Result<Vec<Option<FileSymbols>>, JoinError> {
        self.batch_calls.set(self.batch_calls.get() + 1);
        blobs
            .iter()
            .map(|blob| self.parse_rust_file(blob.path, blob.bytes))
            .collect()
    }
}

/// Writes a framed [`Hello`] followed by `results` to `path` for deterministic
/// mock indexer subprocesses.
fn write_helper_response(path: &Path, results: &[BlobResult]) {
    let mut file = fs::File::create(path).expect("create response file");
    let hello = wire::encode_json(&Hello::current()).expect("encode hello");
    wire::write_frame(&mut file, &hello).expect("write hello");
    for result in results {
        let payload = wire::encode_json(result).expect("encode result");
        wire::write_frame(&mut file, &payload).expect("write result");
    }
    file.flush().expect("flush response");
}

struct LauncherParser<F: Fn() -> Command> {
    launch: F,
    cache: Option<SharedBlobCache>,
    spawns: Cell<usize>,
}

impl<F: Fn() -> Command> LauncherParser<F> {
    fn new(launch: F, cache: Option<SharedBlobCache>) -> Self {
        Self {
            launch,
            cache,
            spawns: Cell::new(0),
        }
    }
}

impl<F: Fn() -> Command> SymbolParser for LauncherParser<F> {
    fn parse_rust_file(&self, path: &str, bytes: &[u8]) -> Result<Option<FileSymbols>, JoinError> {
        let mut results = self.parse_blobs(&[BlobInput {
            path,
            bytes,
            oid: None,
        }])?;
        Ok(results.pop().flatten())
    }

    fn parse_blobs(&self, blobs: &[BlobInput<'_>]) -> Result<Vec<Option<FileSymbols>>, JoinError> {
        parse_blobs_with_launcher(
            &|| {
                self.spawns.set(self.spawns.get() + 1);
                (self.launch)()
            },
            self.cache.as_ref(),
            Duration::from_secs(2),
            MAX_BATCH_BYTES,
            blobs,
        )
    }
}

fn mixed_batch_fixtures() -> (TableMerger, CountingMapParser) {
    let merger = TableMerger::new()
        .insert(
            "clean_base",
            "clean_cur",
            "clean_oth",
            LineMergeOutcome::Clean(b"clean_joined".to_vec()),
        )
        .insert(
            "marked_base",
            "marked_cur",
            "marked_oth",
            LineMergeOutcome::Clean(b"marked_joined".to_vec()),
        )
        .insert(
            "conflict_base",
            "conflict_cur",
            "conflict_oth",
            LineMergeOutcome::Conflict,
        )
        .insert(
            "fail_base",
            "fail_cur",
            "fail_oth",
            LineMergeOutcome::Clean(b"fail_joined".to_vec()),
        )
        .insert(
            "toml_base",
            "toml_cur",
            "toml_oth",
            LineMergeOutcome::Clean(b"toml_joined".to_vec()),
        );

    let parser = CountingMapParser::new()
        .with_symbols(
            "clean_base",
            vec![
                sym("a", SymbolKind::Fn, "a0"),
                sym("b", SymbolKind::Fn, "b0"),
            ],
        )
        .with_symbols(
            "clean_cur",
            vec![
                sym("a", SymbolKind::Fn, "a1"),
                sym("b", SymbolKind::Fn, "b0"),
            ],
        )
        .with_symbols(
            "clean_oth",
            vec![
                sym("a", SymbolKind::Fn, "a0"),
                sym("b", SymbolKind::Fn, "b1"),
            ],
        )
        .with_symbols(
            "clean_joined",
            vec![
                sym("a", SymbolKind::Fn, "a1"),
                sym("b", SymbolKind::Fn, "b1"),
            ],
        )
        .with_symbols("marked_base", vec![sym("f", SymbolKind::Fn, "f0")])
        .with_symbols("marked_cur", vec![sym("f", SymbolKind::Fn, "f1")])
        .with_symbols("marked_oth", vec![sym("f", SymbolKind::Fn, "f2")])
        .with_symbols("marked_joined", vec![sym("f", SymbolKind::Fn, "f3")])
        .with_symbols("fail_base", vec![sym("x", SymbolKind::Fn, "x0")])
        .with_symbols("fail_cur", vec![sym("x", SymbolKind::Fn, "x1")])
        .with_symbols("fail_oth", vec![sym("x", SymbolKind::Fn, "x2")])
        .with_parse_failure("fail_joined");

    (merger, parser)
}

fn batch_item<'a>(
    path: &'a str,
    base: Option<&'a [u8]>,
    current: Option<&'a [u8]>,
    other: Option<&'a [u8]>,
) -> BatchFileSides<'a> {
    BatchFileSides {
        sides: FileSides {
            path,
            base,
            current,
            other,
        },
        oids: SideObjectIds::default(),
    }
}

#[test]
fn batch_join_matches_single_file_across_all_outcomes() {
    let (merger, parser) = mixed_batch_fixtures();
    let oversized = vec![b'z'; 100];
    let batch = [
        batch_item(
            "src/clean.rs",
            Some(b"clean_base"),
            Some(b"clean_cur"),
            Some(b"clean_oth"),
        ),
        batch_item(
            "src/marked.rs",
            Some(b"marked_base"),
            Some(b"marked_cur"),
            Some(b"marked_oth"),
        ),
        batch_item(
            "src/conflict.rs",
            Some(b"conflict_base"),
            Some(b"conflict_cur"),
            Some(b"conflict_oth"),
        ),
        batch_item("assets/bin.rs", Some(b"ok"), Some(b"has\0nul"), Some(b"ok")),
        batch_item(
            "src/oversized.rs",
            Some(&oversized),
            Some(&oversized),
            Some(&oversized),
        ),
        batch_item(
            "src/parse_fail.rs",
            Some(b"fail_base"),
            Some(b"fail_cur"),
            Some(b"fail_oth"),
        ),
        batch_item(
            "Cargo.toml",
            Some(b"toml_base"),
            Some(b"toml_cur"),
            Some(b"toml_oth"),
        ),
        batch_item("src/deleted.rs", Some(b"gone"), None, Some(b"gone")),
    ];

    let batch_outcomes = join_files(&batch, &merger, &parser, 64).unwrap();
    assert_eq!(parser.batch_calls.get(), 1);

    let single_outcomes: Vec<JoinOutcome> = batch
        .iter()
        .map(|file| join_file(file.sides, &merger, &parser, 64).unwrap())
        .collect();
    assert_eq!(batch_outcomes, single_outcomes);
    assert_eq!(
        batch_outcomes[1],
        JoinOutcome::Joined {
            text: "marked_joined".to_owned(),
            both_sides: vec![MarkedSymbol {
                qualname: "f".to_owned(),
                kind: SymbolKind::Fn,
            }],
        }
    );
    assert_eq!(
        batch_outcomes[2],
        JoinOutcome::Held(HoldReason::LineConflict)
    );
    assert_eq!(batch_outcomes[3], JoinOutcome::Held(HoldReason::Binary));
    assert_eq!(batch_outcomes[4], JoinOutcome::Held(HoldReason::TooLarge));
    assert_eq!(
        batch_outcomes[5],
        JoinOutcome::Held(HoldReason::SymbolCheck(SymbolHoldReason::ParseFailed {
            side: JoinSide::Joined,
        }))
    );
}

fn seed_warm_cache(cache: &SharedBlobCache) -> (Vec<SymbolRecord>, Vec<SymbolRecord>) {
    let base_sym = vec![
        sym("a", SymbolKind::Fn, "a0"),
        sym("b", SymbolKind::Fn, "b0"),
    ];
    let cur_sym = vec![
        sym("a", SymbolKind::Fn, "a1"),
        sym("b", SymbolKind::Fn, "b0"),
    ];
    let oth_sym = vec![
        sym("a", SymbolKind::Fn, "a0"),
        sym("b", SymbolKind::Fn, "b1"),
    ];
    let joined_sym = vec![
        sym("a", SymbolKind::Fn, "a1"),
        sym("b", SymbolKind::Fn, "b1"),
    ];
    let mk = |symbols: Vec<SymbolRecord>| BlobIndex::Symbols {
        symbols,
        refs: FileRefs::default(),
    };
    let _ = cache.insert_batch(vec![
        (BlobKey::current(oid(1)), mk(base_sym.clone())),
        (BlobKey::current(oid(2)), mk(oth_sym.clone())),
        (BlobKey::current(oid(3)), mk(base_sym)),
        (BlobKey::current(oid(4)), mk(oth_sym)),
    ]);
    (cur_sym, joined_sym)
}

#[test]
fn batch_join_spawns_once_reuses_cache_and_never_caches_transient_buffers() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = SharedBlobCache::new(DEFAULT_CACHE_BYTES);
    let (cur_sym, joined_sym) = seed_warm_cache(&cache);
    assert_eq!(cache.len(), 4);

    // Only the 4 uncommitted blobs (cur1, joined1, cur2, joined2) should be sent.
    let response_path = tmp.path().join("response.bin");
    let ok = |symbols: Vec<SymbolRecord>| BlobResult::Ok {
        symbols,
        refs: FileRefs::default(),
    };
    write_helper_response(
        &response_path,
        &[
            ok(cur_sym.clone()),
            ok(joined_sym.clone()),
            ok(cur_sym),
            ok(joined_sym),
        ],
    );

    let merger = TableMerger::new()
        .insert("b1", "c1", "o1", LineMergeOutcome::Clean(b"j1".to_vec()))
        .insert("b2", "c2", "o2", LineMergeOutcome::Clean(b"j2".to_vec()));
    let parser = LauncherParser::new(
        || {
            let mut cmd = Command::new("cat");
            cmd.arg(&response_path);
            cmd
        },
        Some(cache.clone()),
    );

    let batch = [
        BatchFileSides {
            sides: FileSides {
                path: "src/one.rs",
                base: Some(b"b1"),
                current: Some(b"c1"),
                other: Some(b"o1"),
            },
            oids: SideObjectIds {
                base: Some(oid(1)),
                current: None,
                other: Some(oid(2)),
            },
        },
        BatchFileSides {
            sides: FileSides {
                path: "src/two.rs",
                base: Some(b"b2"),
                current: Some(b"c2"),
                other: Some(b"o2"),
            },
            oids: SideObjectIds {
                base: Some(oid(3)),
                current: None,
                other: Some(oid(4)),
            },
        },
    ];

    let outcomes = join_files_default(&batch, &merger, &parser).unwrap();
    assert_eq!(
        parser.spawns.get(),
        1,
        "must spawn at most once under 16 MiB"
    );
    assert_eq!(
        cache.len(),
        4,
        "transient current and merged buffers must not be inserted into SharedBlobCache"
    );
    assert_eq!(
        outcomes,
        vec![
            JoinOutcome::Joined {
                text: "j1".to_owned(),
                both_sides: Vec::new(),
            },
            JoinOutcome::Joined {
                text: "j2".to_owned(),
                both_sides: Vec::new(),
            },
        ]
    );
}

#[test]
fn join_files_flushes_pending_rust_in_bounded_byte_chunks() {
    let (merger, parser) = mixed_batch_fixtures();
    let batch = [
        batch_item(
            "src/a.rs",
            Some(b"clean_base"),
            Some(b"clean_cur"),
            Some(b"clean_oth"),
        ),
        batch_item(
            "src/b.rs",
            Some(b"marked_base"),
            Some(b"marked_cur"),
            Some(b"marked_oth"),
        ),
    ];
    let outcomes = super::batch::join_files_with_batch_limit(&batch, &merger, &parser, 64, 50)
        .expect("chunked join");
    assert_eq!(parser.batch_calls.get(), 2, "must flush each file chunk");
    assert_eq!(outcomes.len(), 2);
}
