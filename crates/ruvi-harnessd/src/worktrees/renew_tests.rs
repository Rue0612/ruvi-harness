//! Tests for bringing the user's files to a worktree that nobody works in.

use std::fs;

use super::super::tests::{Fixture, fixture, run_git};
use super::*;

const ID: &str = "project-chat-0";

fn store(fx: &Fixture) -> WorktreeStore {
    WorktreeStore::open(&fx.repo, &fx.data).unwrap()
}

fn commit(fx: &Fixture, text: &str) -> String {
    fs::write(fx.repo.join("a.txt"), text).unwrap();
    run_git(&fx.repo, &["commit", "--quiet", "-am", "more"]);
    store(fx).head().unwrap()
}

#[test]
fn the_worktree_gets_the_files_of_the_commit() {
    let fx = fixture();
    let store = store(&fx);
    let (worktree, _) = store.get_or_remake(ID, || store.head()).unwrap();
    let file = worktree.path.join("a.txt");
    for text in ["two\n", "three\n"] {
        let new = commit(&fx, text);
        store.put_at(&worktree, &new).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
        assert_eq!(store.tip(&worktree.path).unwrap(), new);
    }
}

#[test]
fn a_change_that_should_not_be_there_goes() {
    let fx = fixture();
    let store = store(&fx);
    let (worktree, _) = store.get_or_remake(ID, || store.head()).unwrap();
    let file = worktree.path.join("a.txt");
    fs::write(&file, "changed\n").unwrap();
    store.put_at(&worktree, &store.head().unwrap()).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "one\n");
}

/// Most answers find nothing new, and git writes nothing then.
#[test]
fn the_same_files_stay_as_they_are() {
    let fx = fixture();
    let store = store(&fx);
    let (worktree, _) = store.get_or_remake(ID, || store.head()).unwrap();
    let before = store.tip(&worktree.path).unwrap();
    run_git(
        &fx.repo,
        &["commit", "--quiet", "--allow-empty", "-m", "nothing"],
    );
    store.put_at(&worktree, &store.head().unwrap()).unwrap();
    assert_eq!(store.tip(&worktree.path).unwrap(), before);
}

/// A note that the user changed, added or deleted is so in the chat too.
#[test]
fn the_ignored_files_to_copy_are_as_the_user_has_them_now() {
    let fx = fixture();
    let notes = fx.repo.join("notes");
    fs::write(fx.repo.join(".git/info/exclude"), "/notes/\n").unwrap();
    fs::write(
        fx.repo.join(super::super::WORKTREE_INCLUDE_FILE),
        "/notes/\n",
    )
    .unwrap();
    fs::create_dir(&notes).unwrap();
    fs::write(notes.join("changed.md"), "old\n").unwrap();
    fs::write(notes.join("deleted.md"), "old\n").unwrap();
    let store = store(&fx);
    let head = store.head().unwrap();
    let (worktree, _) = store.get_or_remake(ID, || store.head()).unwrap();
    fs::write(notes.join("changed.md"), "new\n").unwrap();
    fs::remove_file(notes.join("deleted.md")).unwrap();
    fs::write(notes.join("added.md"), "new\n").unwrap();
    store.put_at(&worktree, &head).unwrap();
    let there = |name: &str| fs::read_to_string(worktree.path.join("notes").join(name)).ok();
    let names = ["changed.md", "added.md", "deleted.md"];
    let new = Some("new\n".to_owned());
    assert_eq!(names.map(there), [new.clone(), new, None]);
}
