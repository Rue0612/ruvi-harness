//! Tests for surprise and decay over a real log.

use std::path::Path;

use super::*;
use crate::memory::anchor::Anchor;
use crate::memory::events::{EventKind, Evidence, replay};
use crate::memory::scoring::is_promotable;
use crate::memory::store::{NewNote, Observed};

fn run(memory: &mut Memory, day: u64, pass: bool, failed: &[&str]) -> u64 {
    let seen = Observed {
        key: "cmd".to_owned(),
        pass,
        tree: "tree".to_owned(),
        failed: failed.iter().map(|&test| test.to_owned()).collect(),
    };
    memory.observe(day * DAY_MS, seen).unwrap()
}

fn note(memory: &mut Memory, provenance: Provenance, evidence: Option<Evidence>) -> String {
    let new = NewNote {
        title: "A fact".to_owned(),
        body: String::new(),
        task: None,
        provenance,
        anchors: vec![Anchor::Repo {}],
        evidence,
    };
    memory.add(0, new).unwrap()
}

fn derived() -> Provenance {
    Provenance::Derived {
        what: "test".to_owned(),
    }
}

fn open(dir: &Path) -> Memory {
    Memory::open(dir).unwrap()
}

#[test]
fn a_test_that_always_passed_surprises_when_it_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = open(tmp.path());
    assert!(!is_promotable(memory.surprise_of_failure("cmd", "a")));
    for _ in 0..20 {
        run(&mut memory, 0, true, &[]);
    }
    let bits = memory.surprise_of_failure("cmd", "a");
    assert!((4.4..4.5).contains(&bits), "{bits}");
    assert!(!is_promotable(memory.surprise_of_failure("other", "a")));
    drop(memory);
    let again = open(tmp.path()).surprise_of_failure("cmd", "a");
    assert_eq!(millibits(again), millibits(bits));
}

#[test]
fn each_test_has_its_own_past() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = open(tmp.path());
    for _ in 0..10 {
        run(&mut memory, 0, false, &["flaky"]);
    }
    assert!(!is_promotable(memory.surprise_of_failure("cmd", "flaky")));
    assert!(is_promotable(memory.surprise_of_failure("cmd", "steady")));
}

#[test]
fn a_failure_without_names_says_nothing_of_a_test() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = open(tmp.path());
    for _ in 0..10 {
        run(&mut memory, 0, false, &[]);
    }
    assert!(!is_promotable(memory.surprise_of_failure("cmd", "a")));
}

#[test]
fn only_days_with_activity_make_a_note_fade() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = open(tmp.path());
    let seq = run(&mut memory, 0, false, &["a"]);
    let evidence = Evidence {
        seq,
        millibits: millibits(4.5),
    };
    let ours = note(&mut memory, derived(), Some(evidence));
    let users = note(&mut memory, Provenance::User {}, None);
    memory.promote(0, &ours).unwrap();
    let fresh = memory.strength(memory.note(&ours).unwrap());
    // A year later, one day of work.
    run(&mut memory, 365, true, &[]);
    let rested = memory.strength(memory.note(&ours).unwrap());
    assert!(rested < fresh && rested > fresh * 0.8, "{fresh} {rested}");
    assert_eq!(memory.forget_faded(365 * DAY_MS).unwrap(), [""; 0]);

    for day in 366..366 + 80 {
        run(&mut memory, day, true, &[]);
    }
    let last = 446 * DAY_MS;
    assert_eq!(memory.forget_faded(last).unwrap(), [ours.as_str()]);
    drop(memory);
    let memory = open(tmp.path());
    assert!(memory.note(&ours).is_none());
    assert!(memory.note(&users).is_some(), "the user's own stays");
}

#[test]
fn a_note_that_is_not_promoted_fades_sooner() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = open(tmp.path());
    let (short, long) = (
        note(&mut memory, derived(), None),
        note(&mut memory, derived(), None),
    );
    memory.promote(0, &long).unwrap();
    for day in 1..=20 {
        run(&mut memory, day, true, &[]);
    }
    assert_eq!(memory.forget_faded(20 * DAY_MS).unwrap(), [short]);
}

#[test]
fn a_note_that_is_read_lasts_longer() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = open(tmp.path());
    let (read, unread) = (
        note(&mut memory, derived(), None),
        note(&mut memory, derived(), None),
    );
    for day in 1..=20 {
        run(&mut memory, day, true, &[]);
        if day % 5 == 0 {
            memory.serve(day * DAY_MS, &read, "t").unwrap();
        }
    }
    let of = |memory: &Memory, id: &str| memory.strength(memory.note(id).unwrap());
    let before = of(&memory, &read);
    assert!(before > of(&memory, &unread));
    drop(memory);
    let mut memory = open(tmp.path());
    assert!((of(&memory, &read) - before).abs() < 1e-9);
    assert_eq!(memory.forget_faded(20 * DAY_MS).unwrap(), [unread]);
}

/// An agent that reads a note again and again makes it no stronger than one
/// that read it once, and leaves one line in the log.
#[test]
fn a_note_is_read_once_a_day() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = open(tmp.path());
    let (often, once) = (
        note(&mut memory, derived(), None),
        note(&mut memory, derived(), None),
    );
    for _ in 0..20 {
        memory.serve(DAY_MS, &often, "t").unwrap();
    }
    memory.serve(DAY_MS, &once, "t").unwrap();
    let of = |memory: &Memory, id: &str| memory.strength(memory.note(id).unwrap());
    assert!((of(&memory, &often) - of(&memory, &once)).abs() < f64::EPSILON);
    memory.serve(2 * DAY_MS, &often, "t").unwrap();
    assert!(of(&memory, &often) > of(&memory, &once));
    assert!(memory.serve(DAY_MS, "n99", "t").is_err());
    drop(memory);
    let served = replay(tmp.path()).unwrap().into_iter();
    let served = served.filter(|event| matches!(event.kind, EventKind::Served { .. }));
    assert_eq!(served.count(), 3);
}
