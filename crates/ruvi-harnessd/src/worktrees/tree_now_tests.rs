//! The tree of an agent's files, committed or not.

use std::fs;

use super::super::own::tests::{open, save, start};
use super::super::tests::{fixture, run_git};
use super::{LOOK_DIR, Work};

#[test]
fn it_has_new_changed_and_deleted_files_and_leaves_the_worktree_as_it_was() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    let head = store.tip(&agent.path).unwrap();
    let base = store.tree_of(&head).unwrap();
    let work = || store.work_since(&agent.id, &base).unwrap();
    let nothing = Work {
        tree: base.clone(),
        changed: Vec::new(),
    };
    assert_eq!(work(), nothing);

    fs::remove_file(agent.path.join("a.txt")).unwrap();
    fs::write(agent.path.join("new é.txt"), "new\n").unwrap();
    let status = || run_git(&agent.path, &["status", "--porcelain"]);
    let before = status();
    let now = work();
    assert_eq!(now.changed, ["a.txt", "new é.txt"]);
    assert_eq!(status(), before);
    assert_eq!(store.tip(&agent.path).unwrap(), head);

    // A checkpoint has the same tree.
    save(&store, &agent);
    let tip = store.tip(&agent.path).unwrap();
    assert_eq!(store.tree_of(&tip).unwrap(), now.tree);
    assert_eq!(work(), now);
}

/// What the agent wrote and took back, such as a password, stays nowhere.
#[test]
fn nothing_of_the_files_is_kept() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    let head = store.tip(&agent.path).unwrap();
    let record = store.git_dir_of(&agent).unwrap();
    // Of a look that was stopped.
    fs::create_dir(record.join(LOOK_DIR)).unwrap();
    fs::write(record.join(LOOK_DIR).join("half"), "").unwrap();
    fs::write(agent.path.join("secret.txt"), "secret\n").unwrap();
    let now = store.work_since(&agent.id, &head).unwrap();
    assert_eq!(now.changed, ["secret.txt"]);
    assert!(!record.join(LOOK_DIR).exists());
    let kept = store.repo().run(&["cat-file", "-e", &now.tree]);
    assert!(kept.is_err(), "{kept:?}");
}
