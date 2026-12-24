//! The real, confined helper when one of the files it parses at once is
//! hostile.

use std::fmt::Write as _;
use std::time::Duration;

use ruvi_harnessd::cartography::{BlobIndex, IndexerSandbox, SkipCause, index_blobs};

/// Files in the batch: more than the helper parses at once.
const FILES: usize = 20;
/// Where the hostile file is.
const HOSTILE_AT: usize = 5;
/// Functions in a good file.
const FUNCTIONS: usize = 20;
/// Functions in the good file before the hostile one, so it is still being
/// parsed when the hostile one ends the process.
const SLOW_FUNCTIONS: usize = 8_000;
/// Prefix operators in the hostile file. The bracket check allows them, and
/// they overflow the parser's stack.
const PREFIX_OPERATORS: usize = 300_000;
/// Deadline of one answer. A debug build of the helper is slow, and only the
/// crash matters here.
const TIMEOUT: Duration = Duration::from_secs(30);

fn good_file(file: usize, functions: usize) -> String {
    let mut source = format!("pub fn name_{file}() {{}}\n");
    for function in 0..functions {
        writeln!(source, "fn filler_{function}() {{ call_{function}(); }}").expect("write");
    }
    source
}

/// A crash skips the file that caused it and no other.
pub fn a_crash_skips_only_the_hostile_file(sandbox: &IndexerSandbox) {
    let mut sources: Vec<String> = (0..FILES).map(|file| good_file(file, FUNCTIONS)).collect();
    sources[HOSTILE_AT - 1] = good_file(HOSTILE_AT - 1, SLOW_FUNCTIONS);
    sources[HOSTILE_AT] = format!("fn f() {{ let x = {}1; }}", "!".repeat(PREFIX_OPERATORS));
    let blobs: Vec<&[u8]> = sources.iter().map(String::as_bytes).collect();
    let answers = index_blobs(&|| sandbox.command(), &blobs, TIMEOUT).expect("batch");
    assert_eq!(answers.len(), FILES);
    for (file, answer) in answers.iter().enumerate() {
        match answer {
            BlobIndex::Skipped(cause) => {
                assert_eq!((file, *cause), (HOSTILE_AT, SkipCause::Crashed));
            }
            BlobIndex::Symbols { symbols, .. } => {
                assert_eq!(symbols[0].qualname, format!("name_{file}"));
            }
        }
    }
    assert!(matches!(answers[HOSTILE_AT], BlobIndex::Skipped(_)));
}
