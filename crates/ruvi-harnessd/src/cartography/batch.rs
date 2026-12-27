//! One batch of blobs through the helper.
//!
//! A writer thread sends every blob as a frame while the caller reads the
//! answers, so neither side waits on a full pipe. Each answer has its own
//! deadline. Everything the helper writes is untrusted: frames are capped,
//! the hello must match this build exactly, and every symbol list is checked
//! with [`validate_records`].
//!
//! When the helper ends early (a crash on hostile input), misses a deadline
//! or writes something malformed, the rest of the batch goes to a fresh
//! process. A malformed answer names its blob, which is skipped. A crash or a
//! missed deadline does not: the helper answers the first blob before it
//! reads the next one, then parses several at once, so any of them may be the
//! cause. Only a process that fails on its first blob skips it; otherwise the
//! first blob without an answer is tried again, first in its process. Every
//! process settles at least one blob, so a batch of `n` blobs needs at most
//! `n` processes.

use std::io::{BufReader, BufWriter, Read, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::time::Duration;

use collective::cartography::refs::{FileRefs, validate_refs};
use collective::cartography::symbol::{SymbolRecord, validate_records};
use collective::cartography::wire::{
    self, BlobResult, Hello, MAX_RESULT_BYTES, SkipReason, SourcePosition, WireError,
};

use crate::git_reader::Watchdog;

/// Default deadline of one answer (and of the hello). The parse of one blob
/// is budgeted at 10 ms (design §6); this only stops a stuck helper.
pub const DEFAULT_BLOB_TIMEOUT: Duration = Duration::from_secs(2);
/// Largest hello frame accepted.
const MAX_HELLO_BYTES: u32 = 1024;

/// What one blob yields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlobIndex {
    /// The checked symbols of the blob, in source order, and what they name.
    Symbols {
        /// The symbols.
        symbols: Vec<SymbolRecord>,
        /// Their raw references and the file's imports.
        refs: FileRefs,
    },
    /// No symbols; why.
    Skipped(SkipCause),
}

impl BlobIndex {
    /// Whether this answer is deterministic and worth storing in
    /// [`SharedBlobCache`](super::SharedBlobCache).
    #[must_use]
    pub const fn should_cache(&self) -> bool {
        match self {
            Self::Symbols { .. } => true,
            Self::Skipped(cause) => cause.is_deterministic(),
        }
    }
}

/// Why a blob yields no symbols.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipCause {
    /// The helper skipped it.
    Helper(SkipReason),
    /// The helper could not parse it and said where it stopped.
    ParseError(SourcePosition),
    /// Larger than the reader returns; it was never sent.
    TooLarge,
    /// The helper's symbol list broke the record rules.
    InvalidSymbols,
    /// The helper's answer was too large or did not decode.
    Malformed,
    /// The helper ended while on this blob alone.
    Crashed,
    /// The helper did not answer this blob alone in time and was stopped.
    TimedOut,
}

impl SkipCause {
    /// Whether the same blob would be skipped again for the same reason. A
    /// missed deadline may depend on load, so it is not worth remembering.
    #[must_use]
    pub const fn is_deterministic(self) -> bool {
        !matches!(self, Self::TimedOut)
    }
}

/// Why the helper could not run at all. Unlike a skipped blob, this is not
/// about any one blob.
#[derive(Debug, thiserror::Error)]
pub enum IndexerError {
    /// The process could not be started.
    #[error("cannot start the indexer: {0}")]
    Spawn(#[source] std::io::Error),
    /// The process ended or stalled before its hello.
    #[error("the indexer did not start: {0}")]
    NoHello(String),
    /// The hello names another format, version, hash scheme or parser pin.
    #[error("the indexer is incompatible with this daemon")]
    Incompatible,
}

/// Indexes `blobs` with helper processes made by `launch`, answering one
/// [`BlobIndex`] per blob, in order.
///
/// # Errors
///
/// An [`IndexerError`] when a helper cannot start or is incompatible.
pub fn index_blobs(
    launch: &dyn Fn() -> Command,
    blobs: &[&[u8]],
    timeout: Duration,
) -> Result<Vec<BlobIndex>, IndexerError> {
    let mut answers = Vec::with_capacity(blobs.len());
    while answers.len() < blobs.len() {
        let rest = &blobs[answers.len()..];
        answers.extend(run_once(launch(), rest, timeout)?);
    }
    Ok(answers)
}

/// One helper process over `blobs`: settles a non-empty prefix of them.
fn run_once(
    mut command: Command,
    blobs: &[&[u8]],
    timeout: Duration,
) -> Result<Vec<BlobIndex>, IndexerError> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(IndexerError::Spawn)?;
    let pipes = (child.stdin.take(), child.stdout.take());
    // From here the watchdog owns the child: dropping it kills the process,
    // which also unblocks the writer if the helper stopped reading.
    let watchdog = Watchdog::spawn(child);
    let (Some(stdin), Some(stdout)) = pipes else {
        return Err(IndexerError::NoHello("no pipes".to_owned()));
    };
    std::thread::scope(|scope| {
        scope.spawn(move || feed(stdin, blobs));
        let answers = read_answers(&mut BufReader::new(stdout), &watchdog, blobs.len(), timeout);
        drop(watchdog);
        answers
    })
}

/// Writes every blob as a frame, then closes stdin. Stops at the first
/// write error: the helper is gone and the reader sees why.
fn feed(stdin: ChildStdin, blobs: &[&[u8]]) {
    let mut writer = BufWriter::new(stdin);
    for blob in blobs {
        if wire::write_frame(&mut writer, blob).is_err() {
            return;
        }
    }
    let _ = writer.flush();
}

fn read_answers(
    output: &mut impl Read,
    watchdog: &Watchdog,
    count: usize,
    timeout: Duration,
) -> Result<Vec<BlobIndex>, IndexerError> {
    let hello = match read_within(output, watchdog, timeout, MAX_HELLO_BYTES) {
        Ok(Some(payload)) => payload,
        Ok(None) => return Err(IndexerError::NoHello("it ended first".to_owned())),
        Err(err) => return Err(IndexerError::NoHello(err.to_string())),
    };
    let hello: Hello = wire::decode_json(&hello).map_err(|_| IndexerError::Incompatible)?;
    hello.check().map_err(|_| IndexerError::Incompatible)?;
    let mut answers = Vec::with_capacity(count);
    while answers.len() < count {
        match read_within(output, watchdog, timeout, MAX_RESULT_BYTES) {
            Ok(Some(payload)) => {
                if let Ok(result) = wire::decode_json::<BlobResult>(&payload) {
                    answers.push(accept(result));
                } else {
                    answers.push(BlobIndex::Skipped(SkipCause::Malformed));
                    break;
                }
            }
            Err(WireError::FrameTooLarge { .. }) => {
                answers.push(BlobIndex::Skipped(SkipCause::Malformed));
                break;
            }
            // Another blob may have caused it (see the module docs), so the
            // next process starts with this one.
            Ok(None) | Err(_) if !answers.is_empty() => break,
            Ok(None) | Err(_) => {
                let cause = if watchdog.expired() {
                    SkipCause::TimedOut
                } else {
                    SkipCause::Crashed
                };
                answers.push(BlobIndex::Skipped(cause));
                break;
            }
        }
        // The deadline can pass right as an answer arrives; the process is
        // then killed, so the rest goes to a fresh one.
        if watchdog.expired() {
            break;
        }
    }
    Ok(answers)
}

/// Reads one frame of at most `max` bytes before `timeout` passes.
fn read_within(
    output: &mut impl Read,
    watchdog: &Watchdog,
    timeout: Duration,
    max: u32,
) -> Result<Option<Vec<u8>>, WireError> {
    watchdog.arm(timeout);
    let frame = wire::read_frame(output, max);
    watchdog.disarm();
    frame
}

/// Why the helper skipped a blob. A position counts only with a parse
/// error and only when it is a real place (both counted from 1); the helper
/// reads hostile source, so anything else is dropped.
fn skip_cause(reason: SkipReason, at: Option<SourcePosition>) -> SkipCause {
    match at {
        Some(at) if reason == SkipReason::ParseError && at.line > 0 && at.column > 0 => {
            SkipCause::ParseError(at)
        }
        _ => SkipCause::Helper(reason),
    }
}

/// Turns the helper's answer into a checked [`BlobIndex`].
fn accept(result: BlobResult) -> BlobIndex {
    match result {
        BlobResult::Ok { symbols, refs } => {
            let valid =
                validate_records(&symbols).is_ok() && validate_refs(&refs, symbols.len()).is_ok();
            if valid {
                BlobIndex::Symbols { symbols, refs }
            } else {
                BlobIndex::Skipped(SkipCause::InvalidSymbols)
            }
        }
        BlobResult::Skipped { reason, at } => BlobIndex::Skipped(skip_cause(reason, at)),
    }
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod tests;
