//! Tests for the memories the daemon holds open.

use std::fs;
use std::process::Command;

use collective::memory::anchor::Anchor;
use collective::memory::provenance::Provenance;
use collective::memory::store::{NewNote, Observed};

use super::*;

fn project(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let init = Command::new("git").args(["init", "-q"]).arg(dir).status();
    assert!(init.unwrap().success());
    fs::canonicalize(dir).unwrap()
}

fn memory_dirs(data: &Path) -> usize {
    fs::read_dir(data.join(REPOS_DIR)).map_or(0, Iterator::count)
}

#[test]
fn agents_of_one_project_share_one_memory_and_others_have_their_own() {
    let tmp = tempfile::tempdir().unwrap();
    let (one, other) = (
        project(&tmp.path().join("one")),
        project(&tmp.path().join("b")),
    );
    let memories = ProjectMemories::new(&tmp.path().join("data"));
    let on = MemoryConfig::default();
    let first = memories.of(&one, &on).unwrap();
    let second = memories.clone().of(&one, &on).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert!(!Arc::ptr_eq(&first, &memories.of(&other, &on).unwrap()));
    assert_eq!(memory_dirs(&tmp.path().join("data")), 2);
}

#[test]
fn off_writes_nothing_on_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let root = project(&tmp.path().join("one"));
    let memories = ProjectMemories::new(&tmp.path().join("data"));
    let off = MemoryConfig {
        off_in: vec![root.to_str().unwrap().to_owned()],
        ..MemoryConfig::default()
    };
    assert!(memories.of(&root, &off).is_none());
    assert_eq!(memory_dirs(&tmp.path().join("data")), 0);
}

#[test]
fn a_memory_another_daemon_holds_is_tried_again() {
    let tmp = tempfile::tempdir().unwrap();
    let root = project(&tmp.path().join("one"));
    let holder = ProjectMemories::new(&tmp.path().join("data"));
    let next = ProjectMemories::new(&tmp.path().join("data"));
    let on = MemoryConfig::default();
    assert!(holder.of(&root, &on).is_some());
    assert!(next.of(&root, &on).is_none());
    drop(holder);
    assert!(next.of(&root, &on).is_some());
}

/// Nobody answered for the days with activity that the user has.
#[test]
fn opening_a_memory_deletes_what_nobody_answered() {
    const DAY_MS: u64 = 24 * 60 * 60 * 1000;
    let tmp = tempfile::tempdir().unwrap();
    let root = project(&tmp.path().join("one"));
    let data = tmp.path().join("data");
    let on = MemoryConfig::default();
    let add = |memory: &mut Memory| {
        let session_id = "t-1".to_owned();
        let note = NewNote {
            title: "A place".to_owned(),
            body: "Look.".to_owned(),
            task: Some(session_id.clone()),
            provenance: Provenance::Agent {
                agent_id: "a-1".to_owned(),
                session_id,
            },
            anchors: vec![Anchor::Repo {}],
            evidence: None,
        };
        memory.add(0, note)?;
        memory.quarantine(0, "t-1")?;
        for day in 1..=7 {
            let seen = Observed {
                key: "cargo test".to_owned(),
                pass: true,
                tree: "tree".to_owned(),
                failed: Vec::new(),
            };
            memory.observe(day * DAY_MS, seen)?;
        }
        Ok(memory.notes().count())
    };
    let first = ProjectMemories::new(&data).of(&root, &on).unwrap();
    assert_eq!(first.with(add), Some(1));
    drop(first);
    let next = ProjectMemories::new(&data).of(&root, &on).unwrap();
    assert_eq!(next.with(|memory| Ok(memory.notes().count())), Some(0));
}
