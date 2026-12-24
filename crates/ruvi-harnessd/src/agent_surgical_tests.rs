//! The surgical reads over a real directory, with a reader and a symbol
//! source that stand in for Zone C and the parser helper.

use std::path::{Path, PathBuf};

use collective::cartography::ast1::Ast1Hasher;
use collective::cartography::symbol::{LineSpan, SymbolKind, SymbolRecord};
use collective::surgical::text_hash;
use serde_json::json;

use super::*;

const LIB: &str = "pub fn one() -> u32 {\n    1\n}\n\npub fn two() -> u32 {\n    2\n}\n";

/// Reads straight from the directory, as `head -c` would.
#[derive(Debug)]
struct DirReader(PathBuf);

impl FileReader for DirReader {
    fn read(&self, path: &str, limit: u32) -> Result<Vec<u8>, String> {
        let mut bytes = std::fs::read(self.0.join(path)).map_err(|e| e.to_string())?;
        bytes.truncate(usize::try_from(limit).unwrap());
        Ok(bytes)
    }
}

/// The two functions of [`LIB`], whatever the bytes.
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

fn worktree() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("wt");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), LIB).unwrap();
    std::fs::write(root.join(".git"), "gitdir: /elsewhere\n").unwrap();
    (tmp, root)
}

fn reads(root: &Path, symbols: bool) -> SurgicalReads {
    SurgicalReads::new(
        Box::new(DirReader(root.to_path_buf())),
        root.to_path_buf(),
        symbols.then(|| -> Box<dyn SymbolSource> { Box::new(FixedSymbols) }),
    )
}

/// A slice is the exact lines after their header, and the hash from that
/// header turns the next read into one `UNCHANGED` line.
#[test]
fn slice_answers_exact_text_then_unchanged_for_its_hash() {
    let (_tmp, root) = worktree();
    let tools = reads(&root, false);
    let hash = text_hash("pub fn two() -> u32 {\n    2\n}\n");
    let hash = hash.as_str();

    let text = tools
        .read_slice(&json!({ "path": "src/lib.rs", "start": 5, "end": 7 }))
        .unwrap();
    assert_eq!(
        text,
        format!("TEXT src/lib.rs L5-7 {hash}\npub fn two() -> u32 {{\n    2\n}}\n")
    );

    let again = tools
        .read_slice(&json!({ "path": "src/lib.rs", "start": 5, "end": 7, "known": hash }))
        .unwrap();
    assert_eq!(again, format!("UNCHANGED src/lib.rs L5-7 {hash}\n"));
}

/// A symbol is found by name in the symbols of the same bytes.
#[test]
fn symbol_is_read_by_name() {
    let (_tmp, root) = worktree();
    let text = reads(&root, true)
        .read_symbol(&json!({ "path": "./src/lib.rs", "qualname": "one", "kind": "fn" }))
        .unwrap();
    assert!(text.starts_with("TEXT src/lib.rs L1-3 sha256:"), "{text}");
    assert!(text.ends_with("pub fn one() -> u32 {\n    1\n}\n"));
}

/// Without the parser helper, `read_symbol` says so and points to
/// `read_slice`, instead of guessing spans.
#[test]
fn symbol_reads_need_the_parser_helper() {
    let (_tmp, root) = worktree();
    let err = reads(&root, false)
        .read_symbol(&json!({ "path": "src/lib.rs", "qualname": "one" }))
        .unwrap_err();
    assert!(err.contains("read_slice"), "{err}");
}

/// No path leaves the worktree or reaches git's files: not by `..`, an
/// absolute path, a link pointing out, or `.git` itself.
#[cfg(unix)]
#[test]
fn paths_outside_the_worktree_are_refused() {
    let (tmp, root) = worktree();
    std::fs::write(tmp.path().join("secret.txt"), "no\n").unwrap();
    std::os::unix::fs::symlink(tmp.path().join("secret.txt"), root.join("link.txt")).unwrap();
    let tools = reads(&root, false);
    for path in [
        "../secret.txt",
        "/etc/hostname",
        "link.txt",
        ".git",
        "src/../.git",
        "",
    ] {
        let err = tools
            .read_slice(&json!({ "path": path, "start": 1, "end": 1 }))
            .unwrap_err();
        assert!(!err.contains("no\n"), "{path}: {err}");
    }
}

/// A file that is not UTF-8 is refused rather than decoded lossily, so a
/// hash is always of the file's real bytes; so is one past the size cap.
#[test]
fn bytes_that_are_not_text_or_too_large_are_refused() {
    let (_tmp, root) = worktree();
    std::fs::write(root.join("bin.dat"), [0xff, 0xfe, b'\n']).unwrap();
    let big = usize::try_from(MAX_READ_BYTES).unwrap() + 1;
    std::fs::write(root.join("big.txt"), "a".repeat(big)).unwrap();
    let tools = reads(&root, false);

    let err = tools
        .read_slice(&json!({ "path": "bin.dat", "start": 1, "end": 1 }))
        .unwrap_err();
    assert!(err.contains("not UTF-8"), "{err}");
    let err = tools
        .read_slice(&json!({ "path": "big.txt", "start": 1, "end": 1 }))
        .unwrap_err();
    assert!(err.contains("larger than"), "{err}");
}

/// Bad arguments are named in the answer, never a protocol error.
#[test]
fn bad_arguments_are_explained() {
    let (_tmp, root) = worktree();
    let tools = reads(&root, true);
    assert!(
        tools
            .read_slice(&json!({ "path": "src/lib.rs", "start": 0, "end": 1 }))
            .unwrap_err()
            .contains("start")
    );
    assert!(
        tools
            .read_slice(&json!({ "path": "src/lib.rs", "start": 1, "end": 1, "known": "x" }))
            .unwrap_err()
            .contains("known")
    );
    assert!(
        tools
            .read_symbol(&json!({ "path": "src/lib.rs", "qualname": "one", "kind": "fun" }))
            .unwrap_err()
            .contains("kind")
    );
}

/// `SurgicalReads::files` confines every path first and reads all valid files
/// in one `read_batch` call while rejecting invalid UTF-8 and escapes.
#[test]
fn surgical_reads_files_batches_ten_files_in_one_call() {
    use std::sync::{Arc, Mutex};

    #[derive(Debug)]
    struct CountingReader {
        root: PathBuf,
        single_calls: Arc<Mutex<usize>>,
        batch_calls: Arc<Mutex<Vec<Vec<String>>>>,
    }

    impl FileReader for CountingReader {
        fn read(&self, path: &str, limit: u32) -> Result<Vec<u8>, String> {
            *self.single_calls.lock().unwrap() += 1;
            let mut bytes = std::fs::read(self.root.join(path)).map_err(|e| e.to_string())?;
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
                    let mut bytes =
                        std::fs::read(self.root.join(path)).map_err(|e| e.to_string())?;
                    bytes.truncate(usize::try_from(limit).unwrap());
                    Ok(bytes)
                })
                .collect()
        }
    }

    let (_tmp, root) = worktree();
    let mut names = Vec::new();
    for i in 0..10 {
        let rel = format!("src/f{i:02}.rs");
        std::fs::write(root.join(&rel), format!("pub fn f{i}() {{}}\n")).unwrap();
        names.push(rel);
    }
    std::fs::write(root.join("src/bin.rs"), [0xff, 0xfe]).unwrap();

    let single_calls = Arc::new(Mutex::new(0));
    let batch_calls = Arc::new(Mutex::new(Vec::new()));
    let tools = SurgicalReads::new(
        Box::new(CountingReader {
            root: root.clone(),
            single_calls: Arc::clone(&single_calls),
            batch_calls: Arc::clone(&batch_calls),
        }),
        root,
        None,
    );

    let mut input: Vec<&str> = names.iter().map(String::as_str).collect();
    input.push("../escape.rs");
    input.push("src/bin.rs");
    let results = tools.files(&input);

    assert_eq!(*single_calls.lock().unwrap(), 0);
    let batches = batch_calls.lock().unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].len(), 11);
    assert_eq!(results.len(), 12);
    for (i, res) in results[..10].iter().enumerate() {
        assert_eq!(
            res.as_ref().unwrap(),
            &(names[i].clone(), format!("pub fn f{i}() {{}}\n"))
        );
    }
    assert!(results[10].is_err());
    assert!(results[11].as_ref().unwrap_err().contains("not UTF-8"));
}
