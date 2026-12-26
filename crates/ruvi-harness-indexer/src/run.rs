//! The stdin → stdout loop.
//!
//! Parsing runs on one worker thread with a fixed stack, so the recursion
//! headroom does not depend on how the process was started. `syn` has no
//! nesting limit; the bracket pre-check bounds the deepest recursion, and
//! anything it misses (for example a long run of prefix operators) can only
//! overflow the stack, which aborts the process. The daemon sees the frames
//! written so far and goes on with a fresh process.
//!
//! The first blob is answered before the second is read, and the daemon
//! relies on it: only a crash with no answer at all names the file to skip
//! (design §1), because later blobs are parsed several at a time.

use std::collections::BTreeMap;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::ExitCode;
use std::sync::mpsc;
use std::thread;

use crate::contracts::contracts_of;
use crate::index::{index_blob, index_whole};
use crate::pool::{self, WorkerPool};
use crate::stubs::stubs_of;
use collective::cartography::wire::{
    self, BlobResult, Hello, MAX_BLOB_BYTES, SkipReason, WireError,
};

/// What the helper answers for each blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Its symbols and references.
    Index,
    /// Its broken bodies.
    Stubs,
    /// Whether it keeps contracts.
    Contracts,
}

/// Stack of the parsing thread. Bracket depth is capped by
/// [`crate::precheck::MAX_BRACKET_DEPTH`]; this leaves ample room for it.
pub(crate) const PARSE_STACK_BYTES: usize = 64 * 1024 * 1024;

/// Name of the parsing thread, shown in a crash message.
const PARSE_THREAD_NAME: &str = "indexer";

/// Runs the helper on the process's stdin and stdout.
pub fn run_stdio(mode: Mode) -> ExitCode {
    let worker = thread::Builder::new()
        .name(PARSE_THREAD_NAME.to_owned())
        .stack_size(PARSE_STACK_BYTES)
        .spawn(move || {
            let stdin = io::stdin().lock();
            let stdout = io::stdout().lock();
            serve(
                &mut BufReader::new(stdin),
                &mut BufWriter::new(stdout),
                mode,
            )
        });
    let outcome = match worker {
        Ok(handle) => handle.join(),
        Err(err) => {
            eprintln!("ruvi-harness-indexer: cannot start the parser thread: {err}");
            return ExitCode::FAILURE;
        }
    };
    match outcome {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(err)) => {
            eprintln!("ruvi-harness-indexer: {err}");
            ExitCode::FAILURE
        }
        Err(_) => ExitCode::FAILURE,
    }
}

/// Writes the hello, then answers every blob frame in order until the end
/// of input. Each answer is flushed at once, so the daemon can stream.
///
/// # Errors
///
/// A [`WireError`] when the input is truncated or the output fails.
pub fn serve<R: Read, W: Write>(
    input: &mut R,
    output: &mut W,
    mode: Mode,
) -> Result<(), WireError> {
    send(output, &wire::encode_json(&Hello::current())?)?;
    match mode {
        Mode::Stubs => serve_each(input, output, |blob| wire::encode_json(&stubs_of(blob))),
        Mode::Contracts => serve_each(input, output, |blob| wire::encode_json(&contracts_of(blob))),
        Mode::Index => serve_index(input, output),
    }
}

/// Serial loop of the modes that index nothing. A blob or an answer that is
/// too long gets the answer of an empty blob.
fn serve_each<R: Read, W: Write>(
    input: &mut R,
    output: &mut W,
    answer: fn(&[u8]) -> Result<Vec<u8>, WireError>,
) -> Result<(), WireError> {
    while let Some(len) = wire::read_frame_len(input)? {
        let blob = if len > MAX_BLOB_BYTES {
            wire::skip_payload(input, len)?;
            Vec::new()
        } else {
            wire::read_payload(input, len)?
        };
        let encoded = answer(&blob)?;
        let fits = u32::try_from(encoded.len()).is_ok_and(|len| len <= wire::MAX_RESULT_BYTES);
        send(output, &if fits { encoded } else { answer(&[])? })?;
    }
    Ok(())
}

/// Indexing loop: handles the first blob directly on the calling thread so
/// single-blob requests pay no cross-file queue overhead (while large files
/// still use the persistent part pool), then pipelines subsequent blobs across
/// the persistent worker pool in a bounded window.
fn serve_index<R: Read, W: Write>(input: &mut R, output: &mut W) -> Result<(), WireError> {
    let Some(first_len) = wire::read_frame_len(input)? else {
        return Ok(());
    };
    let first = read_and_index_one(input, first_len)?;
    send(output, &encode_result(&first)?)?;

    let Some(second_len) = wire::read_frame_len(input)? else {
        return Ok(());
    };
    let workers = pool::worker_count();
    if workers < 2 {
        serve_index_serial(input, output, second_len)
    } else {
        serve_index_pipelined(input, output, second_len, pool::global(), workers * 2)
    }
}

/// Reads and indexes one blob synchronously on the calling thread.
fn read_and_index_one<R: Read>(input: &mut R, len: u32) -> Result<BlobResult, WireError> {
    if len > MAX_BLOB_BYTES {
        wire::skip_payload(input, len)?;
        Ok(too_large_result())
    } else {
        Ok(index_blob(&wire::read_payload(input, len)?))
    }
}

/// Serial fallback for single-core environments.
fn serve_index_serial<R: Read, W: Write>(
    input: &mut R,
    output: &mut W,
    first_len: u32,
) -> Result<(), WireError> {
    let mut pending = Some(first_len);
    while let Some(len) = pending.take() {
        let result = read_and_index_one(input, len)?;
        send(output, &encode_result(&result)?)?;
        pending = wire::read_frame_len(input)?;
    }
    Ok(())
}

/// Encoded answer frame paired with its input sequence number.
type ReadyFrame = (u64, Result<Vec<u8>, WireError>);

/// Pipelines blobs across `pool` with at most `window` blobs in flight,
/// emitting encoded frames to `output` strictly in input order.
pub(crate) fn serve_index_pipelined<R: Read, W: Write>(
    input: &mut R,
    output: &mut W,
    first_len: u32,
    pool: &WorkerPool,
    window: usize,
) -> Result<(), WireError> {
    let window = u64::try_from(window.max(1)).unwrap_or(u64::MAX);
    let (tx, rx) = mpsc::channel::<ReadyFrame>();
    let mut ready = BTreeMap::new();
    let mut next_submit = 0u64;
    let mut next_write = 0u64;
    let mut pending = Some(first_len);

    while let Some(len) = pending.take() {
        drain_ready(&rx, &mut ready, &mut next_write, output)?;
        while next_submit.saturating_sub(next_write) >= window {
            let Ok((seq, encoded)) = rx.recv() else {
                return Err(WireError::Truncated);
            };
            ready.insert(seq, encoded);
            flush_ready(&mut ready, &mut next_write, output)?;
        }

        if len > MAX_BLOB_BYTES {
            if let Err(err) = wire::skip_payload(input, len) {
                drop(tx);
                let _ = drain_remaining(&rx, &mut ready, &mut next_write, next_submit, output);
                return Err(err);
            }
            ready.insert(next_submit, encode_result(&too_large_result()));
            next_submit += 1;
        } else {
            let payload = match wire::read_payload(input, len) {
                Ok(payload) => payload,
                Err(err) => {
                    drop(tx);
                    let _ = drain_remaining(&rx, &mut ready, &mut next_write, next_submit, output);
                    return Err(err);
                }
            };
            let seq = next_submit;
            next_submit += 1;
            let job_tx = tx.clone();
            pool.submit(move || {
                let _ = job_tx.send((seq, caught(|| encode_result(&index_whole(&payload)))));
            });
        }

        drain_ready(&rx, &mut ready, &mut next_write, output)?;
        match wire::read_frame_len(input) {
            Ok(next_len) => pending = next_len,
            Err(err) => {
                drop(tx);
                let _ = drain_remaining(&rx, &mut ready, &mut next_write, next_submit, output);
                return Err(err);
            }
        }
    }

    drop(tx);
    drain_remaining(&rx, &mut ready, &mut next_write, next_submit, output)
}

/// `answer`'s frame. A panic becomes an error that ends the process when the
/// blob's turn to be written comes, so the daemon tries that blob alone
/// instead of waiting for it until the deadline.
pub(crate) fn caught(
    answer: impl FnOnce() -> Result<Vec<u8>, WireError>,
) -> Result<Vec<u8>, WireError> {
    catch_unwind(AssertUnwindSafe(answer))
        .unwrap_or_else(|_| Err(io::Error::other("the parser panicked").into()))
}

/// Pulls any already-completed frames off `rx` without blocking and flushes
/// any contiguous prefix starting at `next_write`.
fn drain_ready<W: Write>(
    rx: &mpsc::Receiver<ReadyFrame>,
    ready: &mut BTreeMap<u64, Result<Vec<u8>, WireError>>,
    next_write: &mut u64,
    output: &mut W,
) -> Result<(), WireError> {
    while let Ok((seq, encoded)) = rx.try_recv() {
        ready.insert(seq, encoded);
    }
    flush_ready(ready, next_write, output)
}

/// Waits for all remaining submitted frames up to `target` and writes them in
/// order.
fn drain_remaining<W: Write>(
    rx: &mpsc::Receiver<ReadyFrame>,
    ready: &mut BTreeMap<u64, Result<Vec<u8>, WireError>>,
    next_write: &mut u64,
    target: u64,
    output: &mut W,
) -> Result<(), WireError> {
    flush_ready(ready, next_write, output)?;
    while *next_write < target {
        let Ok((seq, encoded)) = rx.recv() else {
            return Err(WireError::Truncated);
        };
        ready.insert(seq, encoded);
        flush_ready(ready, next_write, output)?;
    }
    Ok(())
}

/// Writes and flushes every contiguous ready frame starting at `next_write`.
fn flush_ready<W: Write>(
    ready: &mut BTreeMap<u64, Result<Vec<u8>, WireError>>,
    next_write: &mut u64,
    output: &mut W,
) -> Result<(), WireError> {
    let mut wrote = false;
    while let Some(encoded) = ready.remove(next_write) {
        wire::write_frame(output, &encoded?)?;
        *next_write += 1;
        wrote = true;
    }
    if wrote {
        output.flush()?;
    }
    Ok(())
}

fn too_large_result() -> BlobResult {
    BlobResult::Skipped {
        reason: SkipReason::TooLarge,
        at: None,
    }
}

fn encode_result(result: &BlobResult) -> Result<Vec<u8>, WireError> {
    let encoded = wire::encode_json(result)?;
    if encoded.len() <= usize::try_from(wire::MAX_RESULT_BYTES).unwrap_or(usize::MAX) {
        return Ok(encoded);
    }
    wire::encode_json(&BlobResult::Skipped {
        reason: SkipReason::OutputTooLarge,
        at: None,
    })
}

fn send<W: Write>(output: &mut W, payload: &[u8]) -> Result<(), WireError> {
    wire::write_frame(output, payload)?;
    output.flush()?;
    Ok(())
}
