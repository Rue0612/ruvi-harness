//! Runs the built helper binary end to end over its stdin/stdout frames.
//!
//! Covers the contract `ruvi-harnessd` relies on (decision 0009,
//! `docs/cartography-design.md` §1, §4): the hello frame, one answer per
//! blob in order, skips that keep the stream in step, failure on truncated
//! input, frames that survive a crash, and the golden `ast1` corpus.

use std::fmt::Write as _;
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use collective::cartography::symbol::FileSymbols;
use collective::cartography::wire::{
    self, BlobResult, Hello, MAX_BLOB_BYTES, MAX_RESULT_BYTES, SkipReason, SourcePosition,
};

const HELPER: &str = env!("CARGO_BIN_EXE_ruvi-harness-indexer");

/// Set to regenerate the golden file. Only for a deliberate scheme change:
/// a changed golden hash means a new scheme tag (`ast2`), never a drift.
const BLESS_ENV: &str = "RUVI_INDEXER_BLESS";

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus")
        .join(name)
}

fn run_raw(stdin: &[u8]) -> Output {
    let mut child = Command::new(HELPER)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let bytes = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        // The helper may die before reading everything; ignore EPIPE.
        let _ = input.write_all(&bytes);
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    output
}

fn frames(blobs: &[&[u8]]) -> Vec<u8> {
    let mut stdin = Vec::new();
    for blob in blobs {
        wire::write_frame(&mut stdin, blob).unwrap();
    }
    stdin
}

/// The hello (checked) and every answer frame, decoded.
fn answers(stdout: &[u8]) -> Vec<BlobResult> {
    let mut reader = Cursor::new(stdout);
    let hello = wire::read_frame(&mut reader, MAX_RESULT_BYTES)
        .unwrap()
        .unwrap();
    wire::decode_json::<Hello>(&hello).unwrap().check().unwrap();
    let mut out = Vec::new();
    while let Some(frame) = wire::read_frame(&mut reader, MAX_RESULT_BYTES).unwrap() {
        out.push(wire::decode_json(&frame).unwrap());
    }
    out
}

fn run(blobs: &[&[u8]]) -> Vec<BlobResult> {
    let output = run_raw(&frames(blobs));
    assert!(output.status.success(), "{output:?}");
    answers(&output.stdout)
}

fn symbols(result: &BlobResult) -> FileSymbols {
    let BlobResult::Ok { symbols, .. } = result else {
        panic!("skipped: {result:?}");
    };
    // The daemon's own validation must accept what the helper sends.
    FileSymbols::new("src/store.rs".to_owned(), symbols.clone()).unwrap()
}

fn render(symbols: &FileSymbols) -> String {
    let mut out = String::new();
    for s in symbols.symbols() {
        let (start, end) = (s.lines.start, s.lines.end);
        writeln!(
            out,
            "{} {} {start}-{end} {}",
            s.kind,
            s.qualname,
            s.hash.as_str()
        )
        .unwrap();
    }
    out
}

#[test]
fn answers_every_blob_in_order_after_a_hello() {
    // Verifies the stream contract: a valid hello, then exactly one answer
    // per input frame in input order, with skips in place, and a clean exit
    // at the end of input. An empty run still says hello.
    let huge = vec![b' '; usize::try_from(MAX_BLOB_BYTES).unwrap() + 1];
    let results = run(&[b"fn a() {}", b"fn (", &huge, b"", &[0xff], b"struct B;"]);
    assert_eq!(results.len(), 6);
    assert_eq!(symbols(&results[0]).symbols()[0].qualname, "a");
    let skip = |reason| BlobResult::Skipped { reason, at: None };
    // A parse error says where the parser stopped: at the `(` of `fn (`.
    let at = Some(SourcePosition { line: 1, column: 4 });
    assert_eq!(
        results[1],
        BlobResult::Skipped {
            reason: SkipReason::ParseError,
            at
        }
    );
    assert_eq!(results[2], skip(SkipReason::TooLarge));
    assert_eq!(
        results[3],
        BlobResult::Ok {
            symbols: vec![],
            refs: collective::cartography::refs::FileRefs::default(),
        }
    );
    assert_eq!(results[4], skip(SkipReason::NotUtf8));
    assert_eq!(symbols(&results[5]).symbols()[0].qualname, "B");
    assert_eq!(run(&[]), []);
}

#[test]
fn truncated_input_fails_without_a_partial_answer() {
    // Verifies a frame cut short is an error exit, not a guessed answer, so
    // the daemon never indexes a half-sent blob.
    let mut stdin = frames(&[b"fn a() {}", b"fn b() {}"]);
    stdin.truncate(stdin.len() - 2);
    let output = run_raw(&stdin);
    assert!(!output.status.success());
    assert_eq!(answers(&output.stdout).len(), 1);
}

#[test]
fn arguments_other_than_version_and_help_are_refused() {
    // Verifies the helper takes no options that could change its behavior
    // inside the sandbox.
    let output = Command::new(HELPER).arg("--data-dir").output().unwrap();
    assert!(!output.status.success());
    let version = Command::new(HELPER).arg("--version").output().unwrap();
    assert!(version.status.success());
}

#[cfg(target_os = "linux")]
#[test]
fn a_crash_keeps_the_answers_already_written() {
    // Verifies what the daemon relies on when hostile input overflows the
    // parser's stack (a long run of prefix operators, which the bracket
    // pre-check does not bound): the process dies, and every answer before
    // the crashing blob is complete and valid.
    let bomb = format!("fn f() {{ let x = {}1; }}", "!".repeat(3_000_000));
    let output = run_raw(&frames(&[b"fn a() {}", bomb.as_bytes(), b"fn c() {}"]));
    assert!(!output.status.success());
    let results = answers(&output.stdout);
    assert_eq!(results.len(), 1);
    assert_eq!(symbols(&results[0]).symbols()[0].qualname, "a");
}

#[test]
fn golden_corpus_hashes_are_stable() {
    // Verifies the exact `ast1` hashes, kinds, qualnames and lines of a
    // corpus file, pinning the tokens of the `syn` that `ast1` was made
    // with; that a rustfmt-style reformat with docs and comments added keeps
    // every hash; and that one changed token changes only the symbols
    // containing it.
    let source = fs::read(corpus("store.rs")).unwrap();
    let reformatted = fs::read(corpus("store_reformatted.rs")).unwrap();
    let edited = String::from_utf8(source.clone())
        .unwrap()
        .replace("*v > 0", "*v > 1");
    let results = run(&[&source, &reformatted, edited.as_bytes()]);
    let (base, again, changed) = (
        symbols(&results[0]),
        symbols(&results[1]),
        symbols(&results[2]),
    );

    let expected_path = corpus("store.expected");
    let actual = render(&base);
    if std::env::var_os(BLESS_ENV).is_some() {
        fs::write(&expected_path, &actual).unwrap();
    }
    assert_eq!(actual, fs::read_to_string(&expected_path).unwrap());

    let identities = |f: &FileSymbols| -> Vec<_> {
        f.symbols()
            .iter()
            .map(|s| (s.kind, s.qualname.clone(), s.hash.clone()))
            .collect()
    };
    assert_eq!(identities(&base), identities(&again));
    let differing: Vec<_> = base
        .symbols()
        .iter()
        .zip(changed.symbols())
        .filter(|(a, b)| a.hash != b.hash)
        .map(|(a, _)| a.qualname.as_str())
        .collect();
    assert_eq!(differing, ["total"]);
}
