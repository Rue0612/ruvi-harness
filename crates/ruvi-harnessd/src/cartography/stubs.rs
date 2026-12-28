//! One question to `ruvi-harness-indexer` in a mode that indexes nothing: the
//! broken bodies of a file, for mutation testing, or whether it keeps the
//! contracts of a plan. The helper's answer is untrusted: the frames are
//! capped, each read has a deadline and every answer is checked against the
//! text that was sent.

use std::io::{BufReader, Write};
use std::time::Duration;

use collective::cartography::contracts::{self, ContractsAsk, Finding};
use collective::cartography::stubs::{FnStubs, validate_stubs};
use collective::cartography::wire::{self, Hello, MAX_RESULT_BYTES};
use ruvi_harness_sandbox::{Launch, Output, Pipes};
use serde::Deserialize;

use crate::git_reader::Watchdog;

/// The bodies that can be broken in `blob`; none when the helper fails or
/// answers something else.
#[must_use]
pub fn file_stubs(command: impl Launch, blob: &str, timeout: Duration) -> Vec<FnStubs> {
    ask(command, blob.as_bytes(), timeout)
        .map_or_else(Vec::new, |result| validate_stubs(result, blob))
}

/// What the helper finds on the contracts of `question`; `None` when it fails
/// or answers something else.
#[must_use]
pub fn contract_findings(
    command: impl Launch,
    question: &ContractsAsk,
    timeout: Duration,
) -> Option<Vec<Finding>> {
    let frame = wire::encode_json(question).ok()?;
    contracts::validate(ask(command, &frame, timeout)?, question)
}

/// Sends `blob` as the only frame and reads its answer.
fn ask<T: for<'de> Deserialize<'de>>(
    mut command: impl Launch,
    blob: &[u8],
    timeout: Duration,
) -> Option<T> {
    let pipes = Pipes {
        stdin: true,
        stdout: Output::Pipe,
        stderr: Output::Discard,
    };
    let mut child = command.launch(pipes).ok()?;
    let pipes = (child.stdin.take(), child.stdout.take());
    let watchdog = Watchdog::spawn(child);
    let (Some(mut stdin), Some(stdout)) = pipes else {
        return None;
    };
    std::thread::scope(|scope| {
        scope.spawn(move || {
            // A helper that stopped reading shows up on the read side.
            let _ = wire::write_frame(&mut stdin, blob).map(|()| stdin.flush());
        });
        let mut output = BufReader::new(stdout);
        watchdog.arm(timeout);
        let mut frame = || {
            wire::read_frame(&mut output, MAX_RESULT_BYTES)
                .ok()
                .flatten()
        };
        let answer = frame()
            .and_then(|hello| wire::decode_json::<Hello>(&hello).ok())
            .filter(|hello| hello.check().is_ok())
            .and_then(|_| frame())
            .and_then(|frame| wire::decode_json(&frame).ok());
        watchdog.disarm();
        drop(watchdog);
        answer
    })
}
