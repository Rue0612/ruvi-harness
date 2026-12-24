//! The stdin → stdout loop.
//!
//! Parsing runs on one worker thread with a fixed stack, so the recursion
//! headroom does not depend on how the process was started. `syn` has no
//! nesting limit; the bracket pre-check bounds the deepest recursion, and
//! anything it misses (for example a long run of prefix operators) can only
//! overflow the stack, which aborts the process. The daemon sees the frames
//! written so far, attributes the crash to the next blob, and skips it
//! (design §1: a helper crash skips that file).

use std::io::{self, BufReader, BufWriter, Read, Write};
use std::process::ExitCode;
use std::thread;

use collective::cartography::stubs::StubsResult;
use collective::cartography::wire::{
    self, BlobResult, Hello, MAX_BLOB_BYTES, SkipReason, WireError,
};

use crate::index::index_blob;
use crate::stubs::stubs_of;

/// What the helper answers for each blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Its symbols and references.
    Index,
    /// Its broken bodies.
    Stubs,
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
    while let Some(len) = wire::read_frame_len(input)? {
        if mode == Mode::Stubs {
            let result = if len > MAX_BLOB_BYTES {
                wire::skip_payload(input, len)?;
                StubsResult::default()
            } else {
                stubs_of(&wire::read_payload(input, len)?)
            };
            send(output, &encode_stubs(&result)?)?;
            continue;
        }
        let result = if len > MAX_BLOB_BYTES {
            wire::skip_payload(input, len)?;
            BlobResult::Skipped {
                reason: SkipReason::TooLarge,
                at: None,
            }
        } else {
            index_blob(&wire::read_payload(input, len)?)
        };
        send(output, &encode_result(&result)?)?;
    }
    Ok(())
}

/// An answer past the frame cap becomes an empty one.
fn encode_stubs(result: &StubsResult) -> Result<Vec<u8>, WireError> {
    let encoded = wire::encode_json(result)?;
    if encoded.len() <= usize::try_from(wire::MAX_RESULT_BYTES).unwrap_or(usize::MAX) {
        Ok(encoded)
    } else {
        wire::encode_json(&StubsResult::default())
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
