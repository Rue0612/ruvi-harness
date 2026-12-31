//! Copied files that git ignores in the project stay out of an agent's work,
//! whatever ignore rules the agent has in its worktree.

use std::fs;

use super::super::own::tests::{identity, open, save, start};
use super::super::tests::{Fixture, fixture, run_git};
use super::super::{AgentWorktree, WORKTREE_INCLUDE_FILE, WorktreeStore};

const COPIED: &str = "notes/a.md";

/// A project with a folder of notes that only `.git/info/exclude` ignores,
/// and an agent that un-ignored it in its own worktree.
fn unignored() -> (Fixture, WorktreeStore, AgentWorktree) {
    let f = fixture();
    fs::write(f.repo.join(".git/info/exclude"), "/notes/\n/*.local\n").unwrap();
    fs::write(
        f.repo.join(WORKTREE_INCLUDE_FILE),
        "/notes/\n*.local\n*.sample\n",
    )
    .unwrap();
    fs::create_dir(f.repo.join("notes")).unwrap();
    fs::write(f.repo.join(COPIED), "private\n").unwrap();
    let store = open(&f);
    let agent = start(&f, &store);
    assert!(agent.path.join(COPIED).exists());
    fs::write(agent.path.join(".gitignore"), "!/notes/\n!*.local\n").unwrap();
    (f, store, agent)
}

fn files_of(store: &WorktreeStore, commit: &str) -> Vec<String> {
    let list = ["ls-tree", "-r", "--name-only", commit];
    let listed = run_git(store.common_dir(), &list);
    listed.lines().map(str::to_owned).collect()
}

#[test]
fn an_agent_that_unignores_them_gets_them_in_no_commit() {
    let (_f, store, agent) = unignored();
    fs::write(agent.path.join(COPIED), "changed\n").unwrap();
    fs::write(agent.path.join("notes/é \"new\".md"), "new\n").unwrap();
    fs::write(agent.path.join("new.local"), "new\n").unwrap();
    fs::write(agent.path.join("a.txt"), "work\n").unwrap();
    let tip = save(&store, &agent);
    assert_eq!(
        files_of(&store, &tip),
        [".gitignore", WORKTREE_INCLUDE_FILE, "a.txt"]
    );
}

#[test]
fn no_list_of_changes_names_them() {
    let (_f, store, agent) = unignored();
    let base = store.tree_of(&store.tip(&agent.path).unwrap()).unwrap();
    let changed = [".gitignore".to_owned()];
    assert_eq!(store.changed_paths(&agent.id).unwrap(), changed);
    assert_eq!(store.work_since(&agent.id, &base).unwrap().changed, changed);
}

#[test]
fn they_alone_are_no_work() {
    let (_f, store, agent) = unignored();
    save(&store, &agent);
    fs::write(agent.path.join("notes/more.md"), "more\n").unwrap();
    assert!(!store.has_uncommitted(&agent).unwrap());
    assert!(!store.is_dirty(&agent).unwrap());
    assert_eq!(
        store.checkpoint(&agent.id, "again", &identity()).unwrap(),
        None
    );
}

/// `*.sample` names files to copy too, but the project ignores none.
#[test]
fn a_file_that_the_project_does_not_ignore_is_work() {
    let (_f, store, agent) = unignored();
    fs::write(agent.path.join("env.sample"), "A=\n").unwrap();
    let tip = save(&store, &agent);
    assert!(files_of(&store, &tip).contains(&"env.sample".to_owned()));
}

/// Git can't be told to pass over such a name, so it fails.
#[test]
fn one_that_gets_through_stops_the_commit() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let (_f, store, agent) = unignored();
    let before = store.tip(&agent.path).unwrap();
    let name = OsStr::from_bytes(b"notes/\xff.md");
    fs::write(agent.path.join(name), "private\n").unwrap();
    let failed = store.checkpoint(&agent.id, "work", &identity());
    assert!(failed.unwrap_err().to_string().contains("is private"));
    assert_eq!(store.tip(&agent.path).unwrap(), before);
}
