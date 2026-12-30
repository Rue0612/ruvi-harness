//! Tests for the notes that agents propose.

use super::*;
use crate::cartography::symbol::{LineSpan, SymbolKind, SymbolRecord};
use crate::memory::store::NewNote;

const TASK: &str = "t-1";
const OTHER: &str = "t-2";

fn proposed(title: &str, task: &str) -> NewNote {
    NewNote {
        title: title.to_owned(),
        body: "Look there.".to_owned(),
        task: Some(task.to_owned()),
        provenance: Provenance::Agent {
            agent_id: "a-1".to_owned(),
            session_id: task.to_owned(),
        },
        anchors: vec![file_anchor("src/picker.rs", "fn main() {}\n")],
        evidence: None,
    }
}

fn found_by(memory: &Memory, task: &str) -> usize {
    memory.find(task, "picker").len()
}

fn files(all: &[(&str, &[&str])]) -> Vec<FileSymbols> {
    all.iter()
        .map(|(path, names)| {
            let records = names.iter().map(|name| SymbolRecord {
                qualname: (*name).to_owned(),
                kind: SymbolKind::Fn,
                lines: LineSpan { start: 1, end: 1 },
                hash: TaggedHash::parse(&format!("sha256-ast1:{}", "a".repeat(64))).unwrap(),
            });
            FileSymbols::new((*path).to_owned(), records.collect()).unwrap()
        })
        .collect()
}

fn at(path: &str) -> Anchor {
    file_anchor(path, "")
}

#[test]
fn a_note_reaches_other_tasks_only_with_a_yes() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = Memory::open(tmp.path()).unwrap();
    let yes = memory.add(1, proposed("One", TASK)).unwrap();
    let no = memory.add(2, proposed("Two", TASK)).unwrap();
    let others = memory.add(3, proposed("Three", OTHER)).unwrap();
    assert_eq!(memory.waiting(TASK).len(), 2);
    assert_eq!((found_by(&memory, TASK), found_by(&memory, "t-9")), (2, 0));

    memory.keep(4, TASK, &yes, None).unwrap();
    memory.leave_out(5, TASK, &no).unwrap();
    assert!(memory.keep(6, TASK, &others, None).is_err());
    assert!(memory.leave_out(6, TASK, &others).is_err());
    assert_eq!(memory.waiting(TASK).len(), 0);
    assert!(memory.note(&no).is_none(), "a no deletes it");
    assert_eq!(
        memory.waiting(OTHER).len(),
        1,
        "another task's is untouched"
    );

    drop(memory);
    let memory = Memory::open(tmp.path()).unwrap();
    assert_eq!(found_by(&memory, "t-9"), 1, "the yes is in the log");
    assert!(memory.note(&yes).is_some());
}

#[test]
fn an_edited_note_takes_the_place_of_the_old_and_stays_the_agents() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = Memory::open(tmp.path()).unwrap();
    let old = memory.add(1, proposed("One", TASK)).unwrap();
    let edited = |title: &str| EditedNote {
        title: title.to_owned(),
        body: "Look at the picker.".to_owned(),
        anchors: vec![at("src/picker.rs")],
    };
    assert!(memory.keep(2, TASK, &old, Some(edited(""))).is_err());
    assert_eq!(memory.waiting(TASK).len(), 1, "it still waits");

    memory.keep(3, TASK, &old, Some(edited("Better"))).unwrap();
    assert!(memory.note(&old).is_none());
    let found = memory.find("t-9", "picker");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].frontmatter.title, "Better");
    let from = &found[0].frontmatter.provenance;
    assert!(matches!(from, Provenance::Agent { .. }), "never the user's");
    assert!(
        memory.keep(4, TASK, &old, None).is_err(),
        "answered already"
    );
}

#[test]
fn a_quarantined_note_never_asks() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = Memory::open(tmp.path()).unwrap();
    memory.add(1, proposed("One", TASK)).unwrap();
    memory.quarantine(2, TASK).unwrap();
    assert_eq!(memory.waiting(TASK).len(), 0);
}

#[test]
fn the_map_finds_what_its_names_tell() {
    let map = files(&[
        ("src/picker.rs", &["open", "draw_list"]),
        ("src/limits.rs", &["daily_limit"]),
        ("src/day_spend.rs", &["add"]),
    ]);
    let finds = |title: &str, path: &str| map_finds(&map, title, &at(path));
    assert!(finds("The daily limit is in limits.rs", "src/limits.rs"));
    assert!(finds("`picker` is in picker.rs", "src/picker.rs"));
    assert!(!finds("Search is called `picker` here", "src/picker.rs"));
    assert!(!finds(
        "Money used today is added in day_spend.rs",
        "src/day_spend.rs"
    ));
}

#[test]
fn a_place_behind_many_others_is_not_found() {
    let many: Vec<String> = (0..FIRST_RESULTS)
        .map(|n| format!("src/window_{n}.rs"))
        .collect();
    let mut all: Vec<(&str, &[&str])> = many.iter().map(|path| (path.as_str(), &[][..])).collect();
    all.push(("src/frame.rs", &["window"]));
    let title = "The window border is in frame.rs";
    assert!(!map_finds(&files(&all), title, &at("src/frame.rs")));
    assert!(map_finds(&files(&all[1..]), title, &at("src/frame.rs")));
}

#[test]
fn a_file_outside_the_map_is_found_by_its_path() {
    let finds = |title: &str| map_finds(&[], title, &at("docs/release/steps.md"));
    assert!(finds("How to release"));
    assert!(!finds("How a version goes out"));
}

#[test]
fn a_file_hash_is_what_git_gives() {
    // `printf 'a\n' | git hash-object --stdin` in a SHA-256 repository.
    let of_git = "sha256:f8625e43f9e04f24291f77cdbe4c71b3c2a3b0003f60419b3ed06a058d766c8b";
    assert_eq!(file_hash("a\n").as_str(), of_git);
}

/// What waits is answered in its own task, and is no part of what is kept.
#[test]
fn kept_notes_are_listed_newest_first_and_forgotten_one_by_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut memory = Memory::open(dir.path()).unwrap();
    let ids: Vec<String> = ["One", "Two", "Three"]
        .into_iter()
        .map(|title| memory.add(1, proposed(title, TASK)).unwrap())
        .collect();
    for id in &ids[..2] {
        memory.keep(2, TASK, id, None).unwrap();
    }
    let titles = |memory: &Memory| -> Vec<String> {
        let kept = memory.kept().into_iter();
        kept.map(|note| note.frontmatter.title.clone()).collect()
    };
    assert_eq!(titles(&memory), ["Two", "One"]);
    assert!(memory.forget(3, &ids[2]).is_err());
    memory.forget(3, &ids[1]).unwrap();
    assert!(memory.forget(3, &ids[1]).is_err());
    drop(memory);
    let memory = Memory::open(dir.path()).unwrap();
    assert_eq!(titles(&memory), ["One"]);
    assert_eq!(memory.waiting(TASK).len(), 1);
}
