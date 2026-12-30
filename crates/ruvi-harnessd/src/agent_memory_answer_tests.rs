//! Tests for the user's answers to the notes that agents wrote.

use ruvi_harness_sandbox::ExecutionMode;

use super::*;
use crate::agent_memory_search::tests::{CANARY, Fixture, TASK, files, fixture, task};

const TITLE: &str = "Search is called `picker` here";

fn agent() -> Fixture {
    let fx = fixture(Vec::new(), Ok(files(&["src/picker.rs", "src/limits.rs"])));
    let _ = fx.notes.before(Some(task()), "Go".to_owned());
    for (title, at) in [
        (TITLE, "src/picker.rs stops"),
        ("How a version goes out", "docs/steps.md"),
    ] {
        let note = json!({ "title": title, "text": "Look there.", "at": [at] });
        fx.notes.propose(ExecutionMode::Build, &note).unwrap();
    }
    fx
}

fn waiting(fx: &Fixture, open: bool) -> Waiting<'_> {
    Waiting {
        memory: &fx.notes.memory,
        task: TASK,
        notes: if open { Some(&fx.notes) } else { None },
    }
}

fn texts(of: &Waiting<'_>) -> Vec<NoteText> {
    of.all().iter().map(NoteText::of).collect()
}

fn promoted(fx: &Fixture) -> Vec<NoteText> {
    let promoted = |memory: &mut collective::memory::store::Memory| {
        let notes = memory.notes().filter(|note| note.status.promoted);
        Ok(notes.map(NoteText::of).collect())
    };
    fx.notes.memory.with(promoted).unwrap()
}

#[test]
fn the_user_keeps_one_leaves_one_out_and_a_closed_agent_is_no_problem() {
    let fx = agent();
    let all = waiting(&fx, false);
    let notes = texts(&all);
    assert_eq!(notes[0].at, ["src/picker.rs stops"]);
    assert_eq!(notes[1].at, ["docs/steps.md"]);
    let answer = Answer {
        keep: vec![notes[0].clone()],
        leave: vec![notes[1].id.clone()],
    };
    let told = all.answer(&answer);
    assert_eq!(told["kept"], json!([notes[0].id]));
    assert_eq!(told["leftOut"], 1);
    assert_eq!(promoted(&fx), [notes[0].clone()]);
    assert_eq!(texts(&all), []);
    // The same answer again does nothing.
    let again = all.answer(&answer);
    assert_eq!(again["refused"][0]["why"], NOT_WAITING);
    assert_eq!(again["leftOut"], 0);
}

#[test]
fn a_changed_note_is_kept_as_the_user_left_it() {
    let fx = agent();
    let all = waiting(&fx, true);
    let mut note = texts(&all).remove(0);
    note.title = "The list of files is the `picker`".to_owned();
    note.text = "It opens with a search.".to_owned();
    all.keep(&note).unwrap();
    let kept = promoted(&fx).remove(0);
    assert_eq!((&kept.title, &kept.text), (&note.title, &note.text));
    assert_ne!(kept.id, note.id);
    assert_eq!(texts(&all).len(), 1);
}

/// The rules for agents hold for what the user wrote too, and a note that
/// breaks one goes on waiting as it was.
#[test]
fn a_change_that_breaks_a_rule_is_refused_and_the_note_waits() {
    let fx = agent();
    let all = waiting(&fx, true);
    let before = texts(&all);
    let refused = |change: &dyn Fn(&mut NoteText)| {
        let mut note = before[0].clone();
        change(&mut note);
        all.keep(&note).unwrap_err()
    };
    assert!(refused(&|n| n.text = format!("ghp_{}", "a1B2".repeat(9))).contains("secret"));
    assert!(refused(&|n| n.text = String::new()).contains("empty"));
    assert!(refused(&|n| n.title = String::new()).contains("title"));
    assert!(refused(&|n| n.title = "How a version goes out".to_owned()).contains("this title"));
    assert!(refused(&|n| n.at = vec!["gone.md".to_owned()]).contains("gone.md"));
    assert!(refused(&|n| n.at.clear()).contains("`at`"));
    let ran = "Command: cargo test limits\nRun it.";
    assert!(refused(&|n| n.text = ran.to_owned()).contains("not seen passing"));
    let told = |n: &mut NoteText| {
        n.title = "The limits are in limits.rs".to_owned();
        n.at = vec!["src/limits.rs".to_owned()];
    };
    assert!(refused(&told).contains("already finds"));
    assert_eq!(texts(&all), before);
    assert_eq!(promoted(&fx), []);

    let closed = waiting(&fx, false);
    let mut note = before[0].clone();
    note.text = "Other words.".to_owned();
    assert_eq!(closed.keep(&note).unwrap_err(), CLOSED);
    assert!(refused(&|n| n.text = CANARY.to_owned()).contains("secret"));
}
