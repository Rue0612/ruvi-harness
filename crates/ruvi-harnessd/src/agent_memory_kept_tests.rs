//! Tests for the notes that a project keeps.

use std::fs;

use ruvi_harness_sandbox::ExecutionMode;

use super::*;
use crate::agent_memory_search::tests::{Fixture, TASK, files, fixture, limits, task};
use crate::cartography::TreeSymbols;
use crate::test_agent;

#[test]
fn a_kept_note_is_read_and_deleted_and_a_waiting_one_is_neither() {
    let fx = fixture(Vec::new(), Ok(files(&["src/picker.rs"])));
    let _ = fx.notes.before(Some(task()), "Go".to_owned());
    for title in ["Search is called `picker` here", "How a version goes out"] {
        let note = json!({ "title": title, "text": "Look.", "at": ["docs/steps.md"] });
        fx.notes.propose(ExecutionMode::Build, &note).unwrap();
    }
    let memory = &fx.notes.memory;
    assert_eq!(kept(memory), []);
    let ids: Vec<String> = memory
        .with(|memory| {
            let waiting = memory.waiting(TASK).into_iter();
            let ids: Vec<_> = waiting.map(|note| note.frontmatter.id.clone()).collect();
            memory.keep(1, TASK, &ids[0], None)?;
            Ok(ids)
        })
        .unwrap();
    let notes = kept(memory);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].note.at, ["docs/steps.md"]);
    assert!(notes[0].agent.is_some() && !notes[0].quarantined);
    assert_eq!(json!(notes[0])["title"], notes[0].note.title);

    assert_eq!(forget(memory, ids.clone()), ids[..1]);
    assert_eq!(kept(memory), []);
    // Another window may have deleted it first.
    assert_eq!(forget(memory, ids.clone()), ids[..1]);
}

const TITLE: &str = "Search is called `picker` here";

/// An agent with one note that the user kept.
fn with_kept() -> (Fixture, NoteText) {
    let fx = fixture(Vec::new(), Ok(files(&["src/picker.rs", "src/limits.rs"])));
    let _ = fx.notes.before(Some(task()), "Go".to_owned());
    let note = json!({ "title": TITLE, "text": "Look.", "at": ["src/picker.rs stops"] });
    fx.notes.propose(ExecutionMode::Build, &note).unwrap();
    let keep = |memory: &mut collective::memory::store::Memory| {
        let id = memory.waiting(TASK)[0].frontmatter.id.clone();
        memory.keep(1, TASK, &id, None)
    };
    fx.notes.memory.with(keep).unwrap();
    let note = kept(&fx.notes.memory).remove(0).note;
    (fx, note)
}

#[test]
fn a_changed_note_takes_the_place_of_the_old_one() {
    let (fx, mut note) = with_kept();
    assert_eq!(change(&fx.notes, &note), Ok(note.id.clone()), "as it was");
    note.text = "It opens with a search.".to_owned();
    let id = change(&fx.notes, &note).unwrap();
    assert_ne!(id, note.id);
    let now = kept(&fx.notes.memory);
    assert_eq!(now.len(), 1);
    assert_eq!((&now[0].note.id, &now[0].note.text), (&id, &note.text));
    assert_eq!(now[0].agent.as_deref(), Some("a-1"), "still the agent's");
    assert_eq!(change(&fx.notes, &note), Err(GONE.to_owned()));
}

#[test]
fn a_change_that_breaks_a_rule_changes_nothing() {
    let (fx, note) = with_kept();
    let before = kept(&fx.notes.memory);
    let refused = |edit: &dyn Fn(&mut NoteText)| {
        let mut note = note.clone();
        edit(&mut note);
        change(&fx.notes, &note).unwrap_err()
    };
    assert!(refused(&|n| n.text = format!("ghp_{}", "a1B2".repeat(9))).contains("secret"));
    assert!(refused(&|n| n.text = String::new()).contains("empty"));
    assert!(refused(&|n| n.at = vec!["gone.md".to_owned()]).contains("gone.md"));
    let ran = "Command: cargo test limits\nRun it.";
    assert!(refused(&|n| n.text = ran.to_owned()).contains("not seen passing"));
    assert!(refused(&|n| n.title = "x".repeat(101)).contains("title"));
    assert_eq!(kept(&fx.notes.memory), before);

    // A secret left its agent: nothing of it goes back to other tasks.
    fx.notes.quarantine();
    assert_eq!(refused(&|n| n.text = "Fine.".to_owned()), STOPPED);
}

/// It is a fact from a test run, and no longer one with other words.
#[test]
fn a_note_of_the_harness_only_goes() {
    let fx = fixture(limits(), Ok(files(&["src/limits.rs"])));
    let _ = fx.notes.before(Some(task()), "Go".to_owned());
    let promote = |memory: &mut collective::memory::store::Memory| {
        let id = memory.notes().next().unwrap().frontmatter.id.clone();
        memory.promote(1, &id)
    };
    fx.notes.memory.with(promote).unwrap();
    let mut note = kept(&fx.notes.memory).remove(0);
    assert_eq!(note.agent, None);
    note.note.text = "Other words.".to_owned();
    assert_eq!(change(&fx.notes, &note.note), Err(OWN.to_owned()));
}

/// No agent runs: the places are looked for in the user's own files.
#[test]
fn the_places_are_those_of_the_saved_files() {
    let fx = test_agent::fixture();
    let mut files = SavedFiles {
        supervisor: fx.sup.clone(),
        root: fx.repo.clone(),
        commit: Arc::default(),
    };
    fs::create_dir_all(fx.repo.join("docs")).unwrap();
    fs::write(fx.repo.join("docs/steps.md"), "Not committed.\n").unwrap();
    std::os::unix::fs::symlink("/etc/hostname", fx.repo.join("link.md")).unwrap();
    let read = files.texts(&["docs/steps.md", "gone.md", "link.md", "docs", "../x"]);
    let first = ("docs/steps.md".to_owned(), "Not committed.\n".to_owned());
    assert_eq!(read[0], Ok(first));
    for refused in &read[1..] {
        assert!(refused.is_err(), "{refused:?}");
    }

    // The parser needs a sandbox, so its answer for that commit is given.
    let (store, commit) = files.at().unwrap();
    let commit = ObjectId::parse(commit).unwrap();
    let known = crate::agent_test_note::tests::work(
        &[("src/spend.rs", &["add"]), ("src/other.rs", &["sub"])],
        &[],
    );
    let trees = fx.sup.cartography.trees.for_repo(&store.objects()[0]);
    let _ = trees.insert(Some(commit), TreeSymbols::clone(&known.accepted));
    let map = files.files(MapQuery::default()).unwrap();
    assert_eq!(map.files.len(), 2);
    let exact = files.files_at(&["src/spend.rs", "src/spend.rs"]).unwrap();
    assert_eq!(exact.len(), 1);
    assert_eq!(exact[0].path(), "src/spend.rs");
    assert!(files.files_at(&[]).unwrap().is_empty());

    // What changes later is seen by the next change of a note.
    files.commit = Arc::default();
    fs::remove_file(fx.repo.join("docs/steps.md")).unwrap();
    assert!(files.text("docs/steps.md").is_err());
}

/// The notes of a stopped agent, those it only proposed too, are listed with
/// its chat, and when the ones that the user never kept go.
#[test]
fn the_notes_of_a_stopped_agent_say_their_chat() {
    let (fx, note) = with_kept();
    let more =
        json!({ "title": "How a version goes out", "text": "Look.", "at": ["docs/steps.md"] });
    fx.notes.propose(ExecutionMode::Build, &more).unwrap();
    fx.notes.quarantine();
    let notes = kept(&fx.notes.memory);
    let said: Vec<_> = notes
        .iter()
        .map(|n| (n.chat.as_deref(), n.goes_in))
        .collect();
    assert_eq!(said, [(Some(TASK), Some(7)), (Some(TASK), None)]);
    let ids = notes.into_iter().map(|n| n.note.id).collect::<Vec<_>>();
    assert!(ids.contains(&note.id));
    assert_eq!(forget(&fx.notes.memory, ids.clone()), ids);
    assert_eq!(kept(&fx.notes.memory), []);
}
