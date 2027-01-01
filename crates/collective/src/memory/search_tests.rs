//! Tests for which notes an agent gets.

use super::*;
use crate::memory::anchor::TaggedHash;
use crate::memory::provenance::Provenance;
use crate::memory::store::NewNote;

const TASK: &str = "t-1";

fn note(title: &str, path: &str, name: &str) -> NewNote {
    NewNote {
        title: title.to_owned(),
        body: String::new(),
        task: Some("t-0".to_owned()),
        provenance: Provenance::Derived {
            what: "test run".to_owned(),
        },
        anchors: vec![Anchor::Symbol {
            path: path.to_owned(),
            qualname: name.to_owned(),
            symbol_kind: "fn".to_owned(),
            hash: TaggedHash::parse(&format!("sha256-ast1:{}", "a".repeat(64))).unwrap(),
        }],
        evidence: None,
    }
}

fn memory(notes: Vec<NewNote>) -> (tempfile::TempDir, Memory) {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = Memory::open(tmp.path()).unwrap();
    for note in notes {
        memory.add(0, note).unwrap();
    }
    (tmp, memory)
}

fn spend() -> NewNote {
    let title = "`tests::stops` in `src/limits.rs` failed with a change in `src/day_spend.rs`";
    note(title, "src/limits.rs", "tests::stops")
}

fn ids(notes: &[StoredNote]) -> Vec<&str> {
    notes.iter().map(|n| n.frontmatter.id.as_str()).collect()
}

#[test]
fn a_message_gets_only_notes_about_what_it_names() {
    let (_tmp, memory) = memory(vec![spend()]);
    for about in [
        "Fix day_spend.rs please",
        "look at src/limits.rs.",
        "The spend of the day is counted twice",
        "why does `limits.rs` fail?",
    ] {
        assert_eq!(memory.fitting(TASK, about).len(), 1, "{about}");
    }
    for other in [
        "A test failed with a change",
        "It stops when I add a limit",
        "Rename src/main.rs",
        "",
    ] {
        assert_eq!(memory.fitting(TASK, other), [], "{other}");
    }
}

#[test]
fn a_name_like_a_sentence_needs_half_of_its_words() {
    let name = "tests::a_goal_that_stops_after_the_yes_goes_on";
    let (_tmp, memory) = memory(vec![note("A fact", "src/lib.rs", name)]);
    assert_eq!(memory.fitting(TASK, "the goal goes to lib.rs"), []);
    assert_eq!(
        memory.fitting(TASK, "a goal stops after it goes on").len(),
        1
    );
}

#[test]
fn a_search_puts_the_rare_word_first_and_takes_an_id() {
    let (_tmp, memory) = memory(vec![
        note("The counter opens late", "a.rs", "x"),
        note("The counter has a lock", "b.rs", "y"),
        note("The counter is fast", "c.rs", "z"),
    ]);
    let all = memory.find(TASK, "counter");
    assert_eq!(all.len(), 3);
    let found = memory.find(TASK, "counter lock");
    assert_eq!(found[0].frontmatter.title, "The counter has a lock");
    let id = &found[2].frontmatter.id;
    assert_eq!(ids(&memory.find(TASK, id)), [id]);
    assert_eq!(memory.find(TASK, "the and"), []);
}

#[test]
fn an_agents_note_stays_in_its_task() {
    let mut own = spend();
    own.provenance = Provenance::Agent {
        agent_id: "a".to_owned(),
        session_id: "s".to_owned(),
    };
    let (_tmp, mut memory) = memory(vec![own]);
    let about = "src/limits.rs";
    assert_eq!(memory.fitting(TASK, about), []);
    assert_eq!(memory.find(TASK, about), []);
    assert_eq!(memory.find("t-0", about).len(), 1);
    memory.quarantine(0, "s").unwrap();
    assert_eq!(memory.find("t-0", about), []);
}

/// For a conversation that is about all of the project.
#[test]
fn all_titles_start_with_those_that_fit_and_have_no_waiting_note() {
    let mut waits = note("It only waits", "d.rs", "w");
    waits.provenance = Provenance::Agent {
        agent_id: "a".to_owned(),
        session_id: "t-0".to_owned(),
    };
    let (_tmp, memory) = memory(vec![
        note("The counter is fast", "c.rs", "z"),
        spend(),
        waits,
    ]);
    let all = memory.fitting_first(TASK, "Fix day_spend.rs please");
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].frontmatter.title, spend().title);
    assert_eq!(all[1].frontmatter.title, "The counter is fast");
}

#[test]
fn serve_batch_skips_already_read_and_replays_like_sequential_serve() {
    use crate::memory::events::replay;
    use crate::memory::history::DAY_MS;

    let sample = || {
        vec![
            note("First note", "a.rs", "f1"),
            note("Second note", "b.rs", "f2"),
            note("Third note", "c.rs", "f3"),
        ]
    };
    let (seq_tmp, mut seq_mem) = memory(sample());
    let (batch_tmp, mut batch_mem) = memory(sample());

    let ids: Vec<String> = seq_mem.notes().map(|n| n.frontmatter.id.clone()).collect();
    assert_eq!(ids.len(), 3);

    // Day 1: serve first two (with duplicate), then second and third.
    for id in [&ids[0], &ids[1], &ids[0]] {
        seq_mem.serve(DAY_MS, id, TASK).unwrap();
    }
    for id in [&ids[1], &ids[2]] {
        seq_mem.serve(DAY_MS + 1000, id, TASK).unwrap();
    }

    batch_mem
        .serve_batch(DAY_MS, &[&ids[0], &ids[1], &ids[0]], TASK)
        .unwrap();
    batch_mem
        .serve_batch(DAY_MS + 1000, &[&ids[1], &ids[2]], TASK)
        .unwrap();

    // Unknown id fails before writing any events.
    assert!(matches!(
        batch_mem.serve_batch(2 * DAY_MS, &[&ids[0], "n999"], TASK),
        Err(MemoryError::Unknown(ref missing)) if missing == "n999"
    ));

    let seq_events = replay(seq_tmp.path()).unwrap();
    let batch_events = replay(batch_tmp.path()).unwrap();
    assert_eq!(batch_events, seq_events);
}
