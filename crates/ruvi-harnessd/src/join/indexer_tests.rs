//! Unit tests for `IndexerSymbolParser` caching, chunking, and crash isolation
//! via `parse_blobs_with_launcher`.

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
    LineMergeOutcome, LineMerger, SideObjectIds, SymbolHoldReason, SymbolParser,
    join_file_with_oids_default, join_files_default,
};
use crate::cartography::{
    BlobIndex, BlobKey, DEFAULT_CACHE_BYTES, MAX_BATCH_BYTES, SharedBlobCache,
};
use crate::git_reader::ObjectId;

fn oid(n: u8) -> ObjectId {
    let hex = format!("{n:02x}").repeat(20);
    ObjectId::parse(&hex).expect("valid object id")
}

fn sym(qualname: &str, kind: SymbolKind, tag: &str) -> SymbolRecord {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(tag).unwrap();
    SymbolRecord {
        qualname: qualname.to_owned(),
        kind,
        hash: hasher.finish().unwrap(),
        lines: LineSpan { start: 1, end: 1 },
    }
}

type MergeKey = (Vec<u8>, Vec<u8>, Vec<u8>);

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
    timeout: Duration,
    max_batch_bytes: usize,
    spawns: Cell<usize>,
}

impl<F: Fn() -> Command> LauncherParser<F> {
    fn new(launch: F, cache: Option<SharedBlobCache>) -> Self {
        Self {
            launch,
            cache,
            timeout: Duration::from_secs(2),
            max_batch_bytes: MAX_BATCH_BYTES,
            spawns: Cell::new(0),
        }
    }

    fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    fn with_max_batch_bytes(mut self, max_batch_bytes: usize) -> Self {
        self.max_batch_bytes = max_batch_bytes;
        self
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
            self.timeout,
            self.max_batch_bytes,
            blobs,
        )
    }
}

#[test]
fn single_file_with_oids_reuses_cache_and_skips_re_parsing() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = SharedBlobCache::new(DEFAULT_CACHE_BYTES);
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

    let _ = cache.insert_batch(vec![
        (
            BlobKey::current(oid(21)),
            BlobIndex::Symbols {
                symbols: base_sym,
                refs: FileRefs::default(),
            },
        ),
        (
            BlobKey::current(oid(22)),
            BlobIndex::Symbols {
                symbols: oth_sym,
                refs: FileRefs::default(),
            },
        ),
    ]);

    // Only `current` and `joined` are uncached -> helper returns 2 answers.
    let response_path = tmp.path().join("single.bin");
    write_helper_response(
        &response_path,
        &[
            BlobResult::Ok {
                symbols: cur_sym,
                refs: FileRefs::default(),
            },
            BlobResult::Ok {
                symbols: joined_sym,
                refs: FileRefs::default(),
            },
        ],
    );

    let merger = TableMerger::new().insert("b", "c", "o", LineMergeOutcome::Clean(b"j".to_vec()));
    let parser = LauncherParser::new(
        || {
            let mut cmd = Command::new("cat");
            cmd.arg(&response_path);
            cmd
        },
        Some(cache.clone()),
    );

    let outcome = join_file_with_oids_default(
        FileSides {
            path: "src/lib.rs",
            base: Some(b"b"),
            current: Some(b"c"),
            other: Some(b"o"),
        },
        SideObjectIds {
            base: Some(oid(21)),
            current: None,
            other: Some(oid(22)),
        },
        &merger,
        &parser,
    )
    .unwrap();
    assert_eq!(parser.spawns.get(), 1);
    assert_eq!(cache.len(), 2);
    assert_eq!(
        outcome,
        JoinOutcome::Joined {
            text: "j".to_owned(),
            both_sides: Vec::new(),
        }
    );
}

#[test]
fn chunking_splits_batches_at_max_batch_bytes_and_populates_known_oids() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = SharedBlobCache::new(DEFAULT_CACHE_BYTES);
    let response_path = tmp.path().join("two_blobs.bin");
    let ok = BlobResult::Ok {
        symbols: vec![sym("f", SymbolKind::Fn, "f0")],
        refs: FileRefs::default(),
    };
    write_helper_response(&response_path, &[ok.clone(), ok]);

    let parser = LauncherParser::new(
        || {
            let mut cmd = Command::new("cat");
            cmd.arg(&response_path);
            cmd
        },
        Some(cache.clone()),
    )
    .with_max_batch_bytes(25);

    let blobs = [
        BlobInput {
            path: "src/a.rs",
            bytes: b"0123456789",
            oid: Some(oid(10)),
        },
        BlobInput {
            path: "src/b.rs",
            bytes: b"abcdefghij",
            oid: Some(oid(11)),
        },
        BlobInput {
            path: "src/c.rs",
            bytes: b"klmnopqrst",
            oid: Some(oid(12)),
        },
        BlobInput {
            path: "src/d.rs",
            bytes: b"uvwxyz0123",
            oid: None,
        },
    ];
    let parsed = parser.parse_blobs(&blobs).unwrap();
    assert_eq!(parsed.len(), 4);
    assert!(parsed.iter().all(Option::is_some));
    assert_eq!(
        parser.spawns.get(),
        2,
        "4x10B blobs with 25B cap -> 2 chunks"
    );
    assert_eq!(
        cache.len(),
        3,
        "only the 3 Git-backed oids should be cached"
    );
    assert!(cache.get_batch(&[BlobKey::current(oid(10))])[0].is_some());
    assert!(cache.get_batch(&[BlobKey::current(oid(11))])[0].is_some());
    assert!(cache.get_batch(&[BlobKey::current(oid(12))])[0].is_some());
}

#[test]
fn timed_out_skip_is_not_cached_in_shared_blob_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = SharedBlobCache::new(DEFAULT_CACHE_BYTES);
    let hello_path = tmp.path().join("hello_only.bin");
    write_helper_response(&hello_path, &[]);

    let parser = LauncherParser::new(
        || {
            let mut cmd = Command::new("sh");
            cmd.arg("-c")
                .arg("cat \"$1\"; sleep 5")
                .arg("sh")
                .arg(&hello_path);
            cmd
        },
        Some(cache.clone()),
    )
    .with_timeout(Duration::from_millis(80));

    let blob_id = oid(99);
    let parsed = parser
        .parse_blobs(&[BlobInput {
            path: "src/slow.rs",
            bytes: b"fn slow() {}",
            oid: Some(blob_id),
        }])
        .unwrap();
    assert_eq!(parsed.len(), 1);
    assert!(parsed[0].is_none());
    assert!(
        cache.get_batch(&[BlobKey::current(blob_id)])[0].is_none(),
        "SkipCause::TimedOut must never be cached"
    );
}

fn write_crash_helper_script(script: &Path) {
    let hello_json = serde_json::to_string(&Hello::current()).unwrap();
    let ok_for = |records: Vec<SymbolRecord>| {
        serde_json::to_string(&BlobResult::Ok {
            symbols: records,
            refs: FileRefs::default(),
        })
        .unwrap()
    };
    let r_base = ok_for(vec![
        sym("a", SymbolKind::Fn, "a0"),
        sym("b", SymbolKind::Fn, "b0"),
    ]);
    let r_cur = ok_for(vec![
        sym("a", SymbolKind::Fn, "a1"),
        sym("b", SymbolKind::Fn, "b0"),
    ]);
    let r_oth = ok_for(vec![
        sym("a", SymbolKind::Fn, "a0"),
        sym("b", SymbolKind::Fn, "b1"),
    ]);
    let r_joined = ok_for(vec![
        sym("a", SymbolKind::Fn, "a1"),
        sym("b", SymbolKind::Fn, "b1"),
    ]);

    let py_source = format!(
        r#"import struct, sys

HELLO = {hello_json:?}.encode("utf-8")
RESPONSES = {{
    b"base0": {r_base:?}.encode("utf-8"),
    b"cur0": {r_cur:?}.encode("utf-8"),
    b"oth0": {r_oth:?}.encode("utf-8"),
    b"joined0": {r_joined:?}.encode("utf-8"),
    b"base1": {r_base:?}.encode("utf-8"),
    b"cur1": {r_cur:?}.encode("utf-8"),
    b"oth1": {r_oth:?}.encode("utf-8"),
    b"base2": {r_base:?}.encode("utf-8"),
    b"cur2": {r_cur:?}.encode("utf-8"),
    b"oth2": {r_oth:?}.encode("utf-8"),
    b"joined2": {r_joined:?}.encode("utf-8"),
}}

def write_frame(data):
    sys.stdout.buffer.write(struct.pack("<I", len(data)))
    sys.stdout.buffer.write(data)
    sys.stdout.buffer.flush()

def read_exact(n):
    buf = b""
    while len(buf) < n:
        chunk = sys.stdin.buffer.read(n - len(buf))
        if not chunk:
            return None
        buf += chunk
    return buf

write_frame(HELLO)
while True:
    hdr = read_exact(4)
    if hdr is None:
        break
    length = struct.unpack("<I", hdr)[0]
    body = read_exact(length)
    if body is None:
        break
    if b"CRASH" in body:
        sys.exit(1)
    write_frame(RESPONSES[body])
"#
    );
    fs::write(script, py_source).unwrap();
}

#[test]
fn crash_in_one_rust_file_restarts_indexer_and_holds_only_affected_file() {
    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("crash_helper.py");
    write_crash_helper_script(&script);

    let merger = TableMerger::new()
        .insert(
            "base0",
            "cur0",
            "oth0",
            LineMergeOutcome::Clean(b"joined0".to_vec()),
        )
        .insert(
            "base1",
            "cur1",
            "oth1",
            LineMergeOutcome::Clean(b"CRASH_JOINED".to_vec()),
        )
        .insert(
            "base2",
            "cur2",
            "oth2",
            LineMergeOutcome::Clean(b"joined2".to_vec()),
        );
    let parser = LauncherParser::new(
        || {
            let mut cmd = Command::new("python3");
            cmd.arg(&script);
            cmd
        },
        None,
    );

    let item = |path, b, c, o| BatchFileSides {
        sides: FileSides {
            path,
            base: Some(b),
            current: Some(c),
            other: Some(o),
        },
        oids: SideObjectIds::default(),
    };
    let batch = [
        item("src/zero.rs", b"base0", b"cur0", b"oth0"),
        item("src/one.rs", b"base1", b"cur1", b"oth1"),
        item("src/two.rs", b"base2", b"cur2", b"oth2"),
    ];

    let outcomes = join_files_default(&batch, &merger, &parser).unwrap();
    assert!(
        parser.spawns.get() >= 2,
        "indexer must restart after crash on hostile blob"
    );
    assert_eq!(
        outcomes[0],
        JoinOutcome::Joined {
            text: "joined0".to_owned(),
            both_sides: Vec::new(),
        }
    );
    assert_eq!(
        outcomes[1],
        JoinOutcome::Held(HoldReason::SymbolCheck(SymbolHoldReason::ParseFailed {
            side: JoinSide::Joined,
        }))
    );
    assert_eq!(
        outcomes[2],
        JoinOutcome::Joined {
            text: "joined2".to_owned(),
            both_sides: Vec::new(),
        }
    );
}
