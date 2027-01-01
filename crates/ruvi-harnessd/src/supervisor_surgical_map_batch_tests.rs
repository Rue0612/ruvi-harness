//! Batch-read regression tests for [`WorktreeMap`].

use std::fmt::Write as _;
use std::fs;
use std::sync::{Arc, Mutex};

use super::*;
use crate::agent_shell_cargo::TurnMode;
use crate::agent_surgical::FileReader;
use crate::agent_zone_c::{CommandConsole, ConsoleRun};
use crate::config::HarnessConfig;

#[derive(Debug)]
struct StaticGit(String);

impl CommandConsole for StaticGit {
    fn run(&self, _args: &[String]) -> Result<ConsoleRun, String> {
        Ok(ConsoleRun {
            exit_code: Some(0),
            stdout: self.0.clone(),
            ..ConsoleRun::default()
        })
    }
}

#[derive(Debug)]
struct CountingReader {
    root: PathBuf,
    single_calls: Arc<Mutex<usize>>,
    batch_calls: Arc<Mutex<Vec<Vec<String>>>>,
}

impl FileReader for CountingReader {
    fn read(&self, path: &str, limit: u32) -> Result<Vec<u8>, String> {
        *self.single_calls.lock().unwrap() += 1;
        let mut bytes = fs::read(self.root.join(path)).map_err(|e| e.to_string())?;
        bytes.truncate(usize::try_from(limit).unwrap());
        Ok(bytes)
    }

    fn read_batch(&self, paths: &[&str], limit: u32) -> Vec<Result<Vec<u8>, String>> {
        self.batch_calls
            .lock()
            .unwrap()
            .push(paths.iter().map(|&p| p.to_owned()).collect());
        paths
            .iter()
            .map(|path| {
                let mut bytes = fs::read(self.root.join(path)).map_err(|e| e.to_string())?;
                bytes.truncate(usize::try_from(limit).unwrap());
                Ok(bytes)
            })
            .collect()
    }
}

/// Regression: `WorktreeMap::files` issues one `read_batch` call for 10
/// changed `.rs` files instead of 10 individual reads.
#[test]
fn worktree_map_batches_ten_changed_rust_files_in_one_call() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("wt");
    fs::create_dir_all(wt.join("src")).unwrap();
    let mut status = String::from("# branch.oid (initial)\0");
    let mut expected = Vec::new();
    for i in 0..10 {
        let rel = format!("src/m{i:02}.rs");
        fs::write(wt.join(&rel), format!("pub fn m{i}() {{}}\n")).unwrap();
        let _ = write!(status, "? {rel}\0");
        expected.push(rel);
    }
    let wt = wt.canonicalize().unwrap();
    let mode = Arc::new(TurnMode::default());
    let git = Arc::new(ShellGit::new(Box::new(StaticGit(status)), wt.clone(), mode));
    let single_calls = Arc::new(Mutex::new(0));
    let batch_calls = Arc::new(Mutex::new(Vec::new()));
    let reads = Arc::new(SurgicalReads::new(
        Box::new(CountingReader {
            root: wt.clone(),
            single_calls: Arc::clone(&single_calls),
            batch_calls: Arc::clone(&batch_calls),
        }),
        wt.clone(),
        None,
    ));
    let supervisor = Supervisor::with_config(tmp.path().join("data"), HarnessConfig::default());
    let map = WorktreeMap::new(supervisor, wt, git, reads);

    // `indexer_sandbox()` may fail without Ruvi's service, after the batch read runs.
    let _ = map.files(MapQuery::default());

    assert_eq!(*single_calls.lock().unwrap(), 0);
    let batches = batch_calls.lock().unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0], expected);
}

/// `slice_committed` matches `MapQuery::matches` across edge cases including
/// disjoint `path_prefix` and `after` (must never panic in `BTreeMap::range`).
#[test]
fn slice_committed_handles_disjoint_and_unicode_bounds() {
    use collective::cartography::symbol::{LineSpan, SymbolKind, SymbolRecord};
    use collective::memory::anchor::TaggedHash;

    const HASH: &str =
        "sha256-ast1:4444444444444444444444444444444444444444444444444444444444444444";
    let sym = SymbolRecord {
        qualname: "f".to_owned(),
        kind: SymbolKind::Fn,
        hash: TaggedHash::parse(HASH).expect("hash"),
        lines: LineSpan { start: 1, end: 2 },
    };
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
            FileSymbols::new(path.to_owned(), vec![sym.clone()]).unwrap(),
        );
    }
    let committed = TreeSymbols {
        tree: ObjectId::parse(&"63".repeat(20)).expect("oid"),
        files,
        skipped: BTreeSet::from(["crates/a/bad.rs".to_owned(), "crates/b/bad.rs".to_owned()]),
        retryable: false,
    };

    for (prefix, after) in [
        ("", None),
        ("", Some("crates/a/lib.rs")),
        ("crates/a/", None),
        ("crates/a/", Some("a/1.rs")),
        ("crates/a/", Some("crates/a/")),
        ("crates/a/", Some("crates/a/lib.rs")),
        ("crates/a/", Some("crates/b/lib.rs")),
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
