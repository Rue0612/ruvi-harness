//! Tests for what happens to the notes of an agent that broke a rule.

use super::*;
use crate::memory::events::{EventKind, PurgeReason, replay};
use crate::memory::history::DAY_MS;
use crate::memory::proposals::file_anchor;
use crate::memory::store::{NewNote, Observed};

const BAD: &str = "t-bad";
const GOOD: &str = "t-good";

fn by(provenance: Provenance) -> NewNote {
    NewNote {
        title: "The picker is in list.rs".to_owned(),
        body: "Look there.".to_owned(),
        task: None,
        provenance,
        anchors: vec![file_anchor("src/list.rs", "")],
        evidence: None,
    }
}

fn of_task(task: &str) -> NewNote {
    NewNote {
        task: Some(task.to_owned()),
        ..by(Provenance::Agent {
            agent_id: "a-1".to_owned(),
            session_id: task.to_owned(),
        })
    }
}

/// Something happens in the project on each of `days`.
fn work(memory: &mut Memory, days: std::ops::RangeInclusive<u64>) {
    for day in days {
        let seen = Observed {
            key: "cargo test".to_owned(),
            pass: true,
            tree: "tree".to_owned(),
            failed: Vec::new(),
        };
        memory.observe(day * DAY_MS, seen).unwrap();
    }
}

fn ids(memory: &Memory) -> Vec<String> {
    let notes = memory.notes();
    notes.map(|note| note.frontmatter.id.clone()).collect()
}

const LAST: u64 = QUARANTINE_DAYS as u64;

#[test]
fn a_note_that_nobody_kept_goes_when_nobody_answers() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = Memory::open(tmp.path()).unwrap();
    let bad = memory.add(0, of_task(BAD)).unwrap();
    let good = memory.add(0, of_task(GOOD)).unwrap();
    memory.quarantine(0, BAD).unwrap();
    work(&mut memory, 1..=LAST - 1);
    assert_eq!(memory.purge_unanswered(LAST * DAY_MS).unwrap(), [""; 0]);
    work(&mut memory, LAST..=LAST);
    // The days count from the quarantine, also in the next process.
    drop(memory);
    let mut memory = Memory::open(tmp.path()).unwrap();
    assert_eq!(memory.purge_unanswered(LAST * DAY_MS).unwrap(), [bad]);
    assert_eq!(ids(&memory), [good]);
    drop(memory);
    let last = replay(tmp.path()).unwrap().pop().unwrap();
    let is_canary = |kind| {
        let reason = PurgeReason::Canary;
        matches!(kind, EventKind::Tombstone { reason: why, .. } if why == reason)
    };
    assert!(is_canary(last.kind));
}

/// A second alarm doesn't give the notes more time, and a note written after
/// the first gets all of its own.
#[test]
fn the_days_count_from_the_first_alarm_or_from_the_note() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = Memory::open(tmp.path()).unwrap();
    let old = memory.add(0, of_task(BAD)).unwrap();
    memory.quarantine(0, BAD).unwrap();
    work(&mut memory, 1..=LAST);
    let new = memory.add(LAST * DAY_MS, of_task(BAD)).unwrap();
    memory.quarantine(LAST * DAY_MS, BAD).unwrap();
    assert_eq!(memory.purge_unanswered(LAST * DAY_MS).unwrap(), [old]);
    assert_eq!(ids(&memory), [new]);
}

/// Days on which nobody worked are no time to answer.
#[test]
fn a_vacation_is_no_answer() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = Memory::open(tmp.path()).unwrap();
    memory.add(0, of_task(BAD)).unwrap();
    memory.quarantine(0, BAD).unwrap();
    work(&mut memory, 90..=90);
    assert_eq!(memory.purge_unanswered(90 * DAY_MS).unwrap(), [""; 0]);
}

/// The user said yes to it once, so only the user deletes it.
#[test]
fn a_note_that_the_user_kept_waits_for_their_answer() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = Memory::open(tmp.path()).unwrap();
    let kept = memory.add(0, of_task(BAD)).unwrap();
    memory.keep(0, BAD, &kept, None).unwrap();
    memory.quarantine(0, BAD).unwrap();
    work(&mut memory, 1..=200);
    let now = 200 * DAY_MS;
    assert_eq!(memory.purge_unanswered(now).unwrap(), [""; 0]);
    assert_eq!(memory.forget_faded(now).unwrap(), [""; 0]);
    memory.forget(now, &kept).unwrap();
    drop(memory);
    let last = replay(tmp.path()).unwrap().pop().unwrap();
    let EventKind::Tombstone { reason, .. } = last.kind else {
        panic!("{last:?}");
    };
    assert_eq!(reason, PurgeReason::Canary, "the log says why it went");
}

/// A chat that never ends could go on writing notes that nobody gets.
#[test]
fn a_stopped_session_is_known_also_without_a_note() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = Memory::open(tmp.path()).unwrap();
    memory.quarantine(1, "s").unwrap();
    assert!(memory.is_stopped("s") && !memory.is_stopped("other"));
    drop(memory);
    assert!(Memory::open(tmp.path()).unwrap().is_stopped("s"));
}
