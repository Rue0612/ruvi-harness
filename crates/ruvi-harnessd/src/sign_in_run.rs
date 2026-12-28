//! Runs one of the driver's sign-in steps, reading what it says as it comes.

use std::io::{self, BufReader, Read};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::bounded_line::{BoundedLine, read_bounded_line};
use ruvi_harness_sandbox::{Launch, Output, Pipes, RunStop, Running};

/// Longest line that a driver may write.
const MAX_LINE_BYTES: usize = 64 * 1024;
/// Most bytes kept of what it says when it fails.
const MAX_STDERR_BYTES: u64 = 64 * 1024;
/// How often a step looks at its time limit and at a cancel.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// How a step ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// By itself, with its last line.
    Well(String),
    /// By itself, with a failure and what it said about it.
    Badly(String),
    /// It took too long.
    TimedOut,
    /// The user cancelled it.
    Cancelled,
}

/// Runs `command` until it ends, `limit` passes or `stop` is asked, passing
/// each line to `on_line`.
pub(crate) fn follow(
    mut command: impl Launch,
    limit: Duration,
    stop: &RunStop,
    on_line: &mut dyn FnMut(&str),
) -> io::Result<Ended> {
    let deadline = Instant::now() + limit;
    let mut child = command.launch(Pipes {
        stdin: false,
        stdout: Output::Pipe,
        stderr: Output::Pipe,
    })?;
    let lines = child.stdout.take().map(lines_of);
    let stderr = child.stderr.take().map(|pipe| {
        thread::spawn(move || {
            let mut said = Vec::new();
            let mut pipe = pipe;
            let _ = pipe.by_ref().take(MAX_STDERR_BYTES).read_to_end(&mut said);
            // The rest is read too, or the driver would wait on a full pipe.
            let _ = io::copy(&mut pipe, &mut io::sink());
            String::from_utf8_lossy(&said).into_owned()
        })
    });
    let mut last = String::new();
    let ended = wait(&mut child, lines, deadline, stop, &mut |line| {
        on_line(&line);
        last = line;
    });
    if !matches!(ended, Ok(None)) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let said = stderr.and_then(|reader| reader.join().ok());
    Ok(match ended? {
        Some(ended) => ended,
        None if status.success() => Ended::Well(last),
        None => Ended::Badly(said.unwrap_or_default()),
    })
}

/// `None` once the child ended by itself and all its lines were read.
fn wait(
    child: &mut Running,
    lines: Option<Receiver<String>>,
    deadline: Instant,
    stop: &RunStop,
    on_line: &mut dyn FnMut(String),
) -> io::Result<Option<Ended>> {
    let mut lines = lines;
    loop {
        if stop.is_stopped() {
            return Ok(Some(Ended::Cancelled));
        }
        if Instant::now() >= deadline {
            return Ok(Some(Ended::TimedOut));
        }
        match lines.as_ref().map(|lines| lines.recv_timeout(LOOK_EVERY)) {
            Some(Ok(line)) => on_line(line),
            Some(Err(RecvTimeoutError::Timeout)) => {}
            Some(Err(RecvTimeoutError::Disconnected)) => lines = None,
            None if child.try_wait()?.is_some() => return Ok(None),
            None => thread::sleep(LOOK_EVERY),
        }
    }
}

fn lines_of(pipe: impl Read + Send + 'static) -> Receiver<String> {
    let (said, lines) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut pipe = BufReader::new(pipe);
        while let Ok(BoundedLine::Line(line)) = read_bounded_line(&mut pipe, MAX_LINE_BYTES) {
            if said.send(line).is_err() {
                return;
            }
        }
    });
    lines
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    const LONG: Duration = Duration::from_secs(30);

    fn sh(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn every_line_is_passed_on_before_the_end() {
        let mut seen = Vec::new();
        let ended = follow(
            sh("echo one; echo two"),
            LONG,
            &RunStop::default(),
            &mut |line| seen.push(line.to_owned()),
        );
        assert_eq!(ended.unwrap(), Ended::Well("two".to_owned()));
        assert_eq!(seen, ["one", "two"]);
    }

    #[test]
    fn a_failure_says_why() {
        let step = sh("echo out; echo no account >&2; exit 1");
        let ended = follow(step, LONG, &RunStop::default(), &mut |_| {});
        assert_eq!(ended.unwrap(), Ended::Badly("no account\n".to_owned()));
    }

    #[test]
    fn it_ends_on_a_cancel_and_at_its_limit() {
        let stop = RunStop::default();
        let cancel = stop.clone();
        let command = sh("echo open; exec sleep 60");
        let ended = follow(command, LONG, &stop, &mut |_| cancel.stop());
        assert_eq!(ended.unwrap(), Ended::Cancelled);

        let limit = Duration::from_millis(50);
        // Even one that closed its output.
        let command = sh("exec sleep 60 >&- 2>&-");
        let ended = follow(command, limit, &RunStop::default(), &mut |_| {});
        assert_eq!(ended.unwrap(), Ended::TimedOut);
    }
}
