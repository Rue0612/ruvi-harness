//! Anchored edits over a real directory, with a reader and a writer that
//! stand in for Zone C.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use collective::cartography::ast1::Ast1Hasher;
use collective::cartography::symbol::{LineSpan, SymbolKind, SymbolRecord};
use collective::surgical::text_hash;
use ruvi_harness_sandbox::ExecutionMode;
use serde_json::json;

use super::*;
use crate::agent_surgical::{FileReader, SymbolSource};

const LIB: &str = "pub fn one() -> u32 {\n    1\n}\n\npub fn two() -> u32 {\n    2\n}\n";
const TWO: &str = "pub fn two() -> u32 {\n    2\n}\n";

#[derive(Debug)]
struct DirReader(PathBuf);

impl FileReader for DirReader {
    fn read(&self, path: &str, limit: u32) -> Result<Vec<u8>, String> {
        let mut bytes = std::fs::read(self.0.join(path)).map_err(|e| e.to_string())?;
        bytes.truncate(usize::try_from(limit).unwrap());
        Ok(bytes)
    }
}

/// Writes into the directory; `garble` writes other bytes, as a file that
/// changed during the write would read back.
#[derive(Debug)]
struct DirWriter {
    root: PathBuf,
    garble: bool,
}

impl FileWriter for DirWriter {
    fn write(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        let bytes = if self.garble {
            b"other\n".as_slice()
        } else {
            bytes
        };
        std::fs::write(self.root.join(path), bytes).map_err(|e| e.to_string())
    }
}

#[derive(Debug)]
struct FixedSymbols;

fn record(qualname: &str, start: u32, end: u32) -> SymbolRecord {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(qualname).unwrap();
    SymbolRecord {
        qualname: qualname.to_owned(),
        kind: SymbolKind::Fn,
        hash: hasher.finish().unwrap(),
        lines: LineSpan { start, end },
    }
}

impl SymbolSource for FixedSymbols {
    fn symbols(&self, _bytes: &[u8]) -> Result<Vec<SymbolRecord>, String> {
        Ok(vec![record("one", 1, 3), record("two", 5, 7)])
    }
}

struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    mode: Arc<TurnMode>,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("wt");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), LIB).unwrap();
        let mode = Arc::new(TurnMode::default());
        mode.set(ExecutionMode::Build);
        Self {
            _tmp: tmp,
            root,
            mode,
        }
    }

    fn edits(&self, garble: bool) -> SurgicalEdits {
        let reads = SurgicalReads::new(
            Box::new(DirReader(self.root.clone())),
            self.root.clone(),
            Some(Box::new(FixedSymbols)),
        );
        let writer = DirWriter {
            root: self.root.clone(),
            garble,
        };
        SurgicalEdits::new(Arc::new(reads), Box::new(writer), Arc::clone(&self.mode))
    }

    fn lib(&self) -> String {
        std::fs::read_to_string(self.root.join("src/lib.rs")).unwrap()
    }
}

fn file_at(root: &Path) -> String {
    std::fs::read_to_string(root.join("src/lib.rs")).unwrap()
}

/// A slice whose hash still matches is replaced, and the answer gives the
/// new lines' span and hash so the next edit can chain.
#[test]
fn slice_edit_replaces_the_lines_it_was_shown() {
    let fx = Fixture::new();
    let new = "pub fn two() -> u32 {\n    22\n}\n";
    let answer = fx
        .edits(false)
        .edit_slice(&json!({
            "path": "src/lib.rs", "start": 5, "end": 7,
            "expected": text_hash(TWO).as_str(), "replacement": new
        }))
        .unwrap();
    assert_eq!(
        answer,
        format!("EDITED src/lib.rs L5-7 {}", text_hash(new).as_str())
    );
    assert_eq!(fx.lib(), LIB.replace(TWO, new));
}

/// A symbol is replaced by name.
#[test]
fn symbol_edit_replaces_the_symbol() {
    let fx = Fixture::new();
    let new = "pub fn one() -> u32 {\n    11\n}\n";
    let one = "pub fn one() -> u32 {\n    1\n}\n";
    fx.edits(false)
        .edit_symbol(&json!({
            "path": "src/lib.rs", "qualname": "one",
            "expected": text_hash(one).as_str(), "replacement": new
        }))
        .unwrap();
    assert_eq!(fx.lib(), LIB.replace(one, new));
}

/// Text that changed since the agent read it is never overwritten.
#[test]
fn stale_hash_writes_nothing() {
    let fx = Fixture::new();
    let err = fx
        .edits(false)
        .edit_slice(&json!({
            "path": "src/lib.rs", "start": 5, "end": 7,
            "expected": text_hash("old\n").as_str(), "replacement": "x\n"
        }))
        .unwrap_err();
    assert!(err.contains("changed since it was read"), "{err}");
    assert_eq!(fx.lib(), LIB);
}

/// Plan mode never edits.
#[test]
fn plan_mode_refuses_edits() {
    let fx = Fixture::new();
    fx.mode.set(ExecutionMode::Plan);
    let err = fx
        .edits(false)
        .edit_slice(&json!({
            "path": "src/lib.rs", "start": 5, "end": 7,
            "expected": text_hash(TWO).as_str(), "replacement": "x\n"
        }))
        .unwrap_err();
    assert!(err.contains("Plan"), "{err}");
    assert_eq!(file_at(&fx.root), LIB);
}

/// When the file does not read back as the edited text, the agent is told
/// to read it again instead of being given a hash that is not true.
#[test]
fn a_write_that_does_not_read_back_is_reported() {
    let fx = Fixture::new();
    let err = fx
        .edits(true)
        .edit_slice(&json!({
            "path": "src/lib.rs", "start": 5, "end": 7,
            "expected": text_hash(TWO).as_str(), "replacement": "x\n"
        }))
        .unwrap_err();
    assert!(err.contains("read it again"), "{err}");
}

/// Edits take the same confined paths as the reads.
#[test]
fn edits_outside_the_worktree_are_refused() {
    let fx = Fixture::new();
    for path in ["../wt/src/lib.rs/../../../x", "/etc/hostname", ".git"] {
        let err = fx
            .edits(false)
            .edit_slice(&json!({
                "path": path, "start": 1, "end": 1,
                "expected": text_hash("x\n").as_str(), "replacement": "y\n"
            }))
            .unwrap_err();
        assert!(!err.is_empty(), "{path}");
    }
    assert_eq!(fx.lib(), LIB);
}
