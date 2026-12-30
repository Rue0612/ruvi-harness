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

fn set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|&id| id.to_owned()).collect()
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

    let shown = set(&[&yes, &no, &others]);
    let kept = memory.answer(4, TASK, &shown, &set(&[&yes, &others]));
    assert_eq!(kept.unwrap(), 1);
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
fn a_note_the_user_did_not_see_goes_on_waiting() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = Memory::open(tmp.path()).unwrap();
    let seen = memory.add(1, proposed("One", TASK)).unwrap();
    let late = memory.add(2, proposed("Two", TASK)).unwrap();
    memory
        .answer(3, TASK, &set(&[&seen]), &set(&[&seen, &late]))
        .unwrap();
    assert_eq!(memory.waiting(TASK).len(), 1);
    assert_eq!(found_by(&memory, "t-9"), 1);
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
