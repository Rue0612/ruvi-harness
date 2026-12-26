//! Tests for ending a run from another thread.

use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::*;
use crate::bwrap::RunOutcome;
use crate::bwrap_exec::wait_with_timeout;

/// Time limit of the runs, which none of them may reach.
const RUN_LIMIT: Duration = Duration::from_secs(60);
/// Longest a stopped run may take to end.
const STOP_LIMIT: Duration = Duration::from_secs(10);
/// Time a run has to start waiting before it is stopped.
const START_TIME: Duration = Duration::from_millis(300);

/// Runs `script` until it ends, `stop` ends it or its time is up.
fn run(script: &str, stop: &RunStop) -> RunOutcome {
    let mut command = Command::new("sh");
    command
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    wait_with_timeout(command, RUN_LIMIT, None, stop).unwrap()
}

/// Stops `script` while it runs and fails unless that ended it.
fn stop_while_running(script: &'static str) {
    let stop = RunStop::default();
    let running = {
        let stop = stop.clone();
        thread::spawn(move || run(script, &stop))
    };
    thread::sleep(START_TIME);
    let stopped = Instant::now();
    stop.stop();
    let outcome = running.join().unwrap();
    assert!(stopped.elapsed() < STOP_LIMIT, "{outcome:?}");
    assert_eq!((outcome.exit_code, outcome.timed_out), (None, false));
}

#[test]
fn a_stop_ends_a_run_in_flight() {
    stop_while_running("exec sleep 600");
}

/// A program that closed its output is waited for in another way.
#[test]
fn a_stop_ends_a_run_that_closed_its_output() {
    stop_while_running("exec sleep 600 >&- 2>&-");
}

#[test]
fn a_run_started_after_the_stop_ends_at_once() {
    let stop = RunStop::default();
    stop.stop();
    let started = Instant::now();
    assert_eq!(run("exec sleep 600", &stop).exit_code, None);
    assert!(started.elapsed() < STOP_LIMIT);
}
