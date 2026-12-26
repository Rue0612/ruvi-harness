//! One confined git command whose output is read whole, with a size cap and
//! a wall-clock deadline.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::error::GitReadError;
use super::watchdog::Watchdog;

/// Bytes of stderr kept for an error message; the rest is drained unread.
pub const MAX_STDERR_BYTES: usize = 1024;

/// Runs `command` (named `name` in errors) and answers its stdout, failing
/// when it prints more than `max_stdout` bytes, exits unsuccessfully or runs
/// past `timeout`.
pub fn run(
    command: Command,
    name: &'static str,
    max_stdout: usize,
    timeout: Duration,
) -> Result<Vec<u8>, GitReadError> {
    run_with_input(command, name, Vec::new(), max_stdout, timeout)
}

/// Like [`run`], with `input` as its stdin.
pub fn run_with_input(
    mut command: Command,
    name: &'static str,
    input: Vec<u8>,
    max_stdout: usize,
    timeout: Duration,
) -> Result<Vec<u8>, GitReadError> {
    let stdin = if input.is_empty() {
        Stdio::null()
    } else {
        Stdio::piped()
    };
    let mut child = command
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| GitReadError::Spawn {
            command: name,
            source,
        })?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(failed(name, "no output pipes".to_owned()));
    };
    if let Some(mut stdin) = child.stdin.take() {
        // On its own thread, since git answers before it has read all. When
        // git ends early the write fails, and its status says why.
        std::thread::spawn(move || stdin.write_all(&input));
    }
    let watchdog = Watchdog::spawn(child);
    watchdog.arm(timeout);
    let stderr_reader = std::thread::spawn(move || read_capped(stderr, MAX_STDERR_BYTES));
    let mut output = Vec::new();
    let limit = u64::try_from(max_stdout)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let read = stdout.take(limit).read_to_end(&mut output);
    if output.len() > max_stdout {
        drop(watchdog);
        return Err(GitReadError::OutputTooLarge { command: name });
    }
    let finished = watchdog.finish();
    let stderr = stderr_reader.join().unwrap_or_default();
    if finished.expired {
        return Err(GitReadError::Timeout { command: name });
    }
    if let Err(err) = read {
        return Err(failed(name, err.to_string()));
    }
    match finished.status {
        Some(status) if status.success() => Ok(output),
        status => {
            let status = status.map_or_else(|| "unknown status".to_owned(), |s| s.to_string());
            Err(failed(name, format!("{status}: {}", stderr.trim())))
        }
    }
}

fn failed(command: &'static str, detail: String) -> GitReadError {
    GitReadError::Failed { command, detail }
}

/// Reads up to `max` bytes as lossy text, then drains the rest so the writer
/// never blocks on a full pipe.
fn read_capped(mut reader: impl Read, max: usize) -> String {
    let mut kept = Vec::new();
    let limit = u64::try_from(max).unwrap_or(u64::MAX);
    let _ = reader.by_ref().take(limit).read_to_end(&mut kept);
    let _ = std::io::copy(&mut reader, &mut std::io::sink());
    String::from_utf8_lossy(&kept).into_owned()
}
