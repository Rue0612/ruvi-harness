//! Tests for [`LongRun`] with a plain program in the place of a sandbox.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use super::*;

const LONG: Duration = Duration::from_secs(600);
const SOON: Duration = Duration::from_secs(10);
const SHORT: Duration = Duration::from_millis(200);

/// Says on a channel that it was dropped.
struct Kept(Sender<()>);

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

fn cat(lasts: Duration, stops: &[RunStop]) -> (LongRun, Receiver<()>) {
    let (kept, gone) = mpsc::channel();
    let ends = (Instant::now() + lasts, stops);
    let run = LongRun::start(&mut Command::new("cat"), ends, Kept(kept)).unwrap();
    (run, gone)
}

#[test]
fn it_answers_until_it_is_dropped() {
    let (run, gone) = cat(LONG, &[]);
    let (mut stdin, stdout) = run.take_pipes().unwrap();
    assert!(run.take_pipes().is_none());
    let mut stdout = BufReader::new(stdout);
    for text in ["one\n", "two\n"] {
        stdin.write_all(text.as_bytes()).unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        assert_eq!(line, text);
    }
    assert!(!run.is_ended() && gone.try_recv().is_err());
    drop(run);
    // The program and what was kept for it are gone by then.
    gone.try_recv().unwrap();
    assert_eq!(stdout.read_to_end(&mut Vec::new()).unwrap(), 0);
}

#[test]
fn any_of_its_stops_ends_it() {
    for which in 0..2 {
        let stops = [RunStop::default(), RunStop::default()];
        let (run, gone) = cat(LONG, &stops);
        stops[which].stop();
        // At once: whoever asks next may be in another turn.
        assert!(run.is_ended() && !run.ends_at(Instant::now() + LONG));
        gone.recv_timeout(SOON).unwrap();
    }
    let stopped = RunStop::default();
    stopped.stop();
    let (_run, gone) = cat(LONG, &[stopped]);
    gone.recv_timeout(SOON).unwrap();
}

#[test]
fn its_time_can_be_moved() {
    let (run, gone) = cat(LONG, &[]);
    assert!(run.ends_at(Instant::now() + SHORT));
    gone.recv_timeout(SOON).unwrap();
    assert!(run.is_ended());

    let (run, gone) = cat(SOON, &[]);
    assert!(run.ends_at(Instant::now() + SHORT) && run.ends_at(Instant::now() + LONG));
    assert!(gone.recv_timeout(SHORT * 2).is_err());
}
