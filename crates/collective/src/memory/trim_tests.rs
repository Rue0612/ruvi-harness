//! Tests for what a log loses when it is too large.

use std::io::ErrorKind;

use super::*;
use crate::memory::events::{EVENTS_DIR, EventLog, replay};

fn ran(key: &str) -> EventKind {
    EventKind::Observation {
        key: key.to_owned(),
        pass: true,
        tree: "t".to_owned(),
        failed: Vec::new(),
    }
}

fn read(id: &str) -> EventKind {
    EventKind::Served {
        note_id: id.to_owned(),
        task_id: "t".to_owned(),
    }
}

/// A log with `events`, each with its day, trimmed to `results` bytes.
fn trimmed(events: Vec<(u64, EventKind)>, results: u64) -> Vec<u64> {
    let tmp = tempfile::tempdir().unwrap();
    let mut log = EventLog::open(tmp.path()).unwrap();
    for (day, kind) in events {
        log.append(day * DAY_MS, kind).unwrap();
    }
    drop(log);
    trim(&tmp.path().join(EVENTS_DIR), results).unwrap();
    let left = replay(tmp.path()).unwrap();
    left.iter().map(|event| event.seq).collect()
}

#[test]
fn the_last_results_of_each_command_stay() {
    let mut events = vec![(0, ran("rare"))];
    events.extend((0..SURPRISE_WINDOW + 5).map(|_| (0, ran("often"))));
    let left = trimmed(events, u64::MAX);
    assert_eq!(left.len(), 1 + SURPRISE_WINDOW);
    assert_eq!(left[..2], [1, 7], "the oldest five of one are gone");
}

#[test]
fn the_oldest_results_go_first_and_no_day_is_lost() {
    let events = vec![
        (1, ran("a")),
        (1, ran("b")),
        (2, ran("c")),
        (3, read("n1")),
        (3, ran("d")),
        (3, ran("e")),
    ];
    let one = 100;
    assert_eq!(trimmed(events.clone(), one), [2, 3, 4, 6]);
    assert_eq!(trimmed(events.clone(), 0), [2, 3, 4, 6]);
    assert_eq!(trimmed(events, u64::MAX), [1, 2, 3, 4, 5, 6]);
}

/// A segment that lost everything goes, and a file that a crash left counts
/// for nothing.
#[test]
fn an_empty_segment_goes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let line = |seq: u64| {
        let event = Event {
            v: 1,
            seq,
            at_ms: 0,
            kind: ran("a"),
        };
        serde_json::to_string(&event).unwrap() + "\n"
    };
    fs::write(dir.join("1.jsonl"), line(1)).unwrap();
    fs::write(dir.join("2.jsonl"), line(2) + &line(3)).unwrap();
    fs::write(dir.join("2.new"), "half").unwrap();
    trim(dir, 0).unwrap();
    let gone = fs::metadata(dir.join("1.jsonl")).unwrap_err();
    assert_eq!(gone.kind(), ErrorKind::NotFound);
    assert_eq!(fs::read_to_string(dir.join("2.jsonl")).unwrap(), line(3));
    assert_eq!(size(dir).unwrap(), line(3).len() as u64);
}
