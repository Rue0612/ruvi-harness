//! Tests for the memories the daemon holds open.

use std::fs;
use std::process::Command;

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
