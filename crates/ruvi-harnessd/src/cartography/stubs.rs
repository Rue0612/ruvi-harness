//! One blob through `ruvi-harness-indexer --stubs`, for mutation testing.
//! The helper's answer is untrusted: the frames are capped, each read has a
//! deadline and every entry is checked against the blob that was sent.

use std::io::{BufReader, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

use collective::cartography::stubs::{FnStubs, StubsResult, validate_stubs};
use collective::cartography::wire::{self, Hello, MAX_RESULT_BYTES};

use crate::git_reader::Watchdog;

/// The bodies that can be broken in `blob`; none when the helper fails or
/// answers something else.
#[must_use]
pub fn file_stubs(mut command: Command, blob: &str, timeout: Duration) -> Vec<FnStubs> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return Vec::new();
    };
    let pipes = (child.stdin.take(), child.stdout.take());
    let watchdog = Watchdog::spawn(child);
    let (Some(mut stdin), Some(stdout)) = pipes else {
        return Vec::new();
    };
    std::thread::scope(|scope| {
        scope.spawn(move || {
            // A helper that stopped reading shows up on the read side.
            let _ = wire::write_frame(&mut stdin, blob.as_bytes()).map(|()| stdin.flush());
        });
        let mut output = BufReader::new(stdout);
        watchdog.arm(timeout);
        let answer = wire::read_frame(&mut output, MAX_RESULT_BYTES)
            .ok()
            .flatten()
            .and_then(|hello| wire::decode_json::<Hello>(&hello).ok())
            .filter(|hello| hello.check().is_ok())
            .and_then(|_| {
                wire::read_frame(&mut output, MAX_RESULT_BYTES)
                    .ok()
                    .flatten()
            })
            .and_then(|frame| wire::decode_json::<StubsResult>(&frame).ok());
        watchdog.disarm();
        drop(watchdog);
        answer.map_or_else(Vec::new, |result| validate_stubs(result, blob))
    })
}
