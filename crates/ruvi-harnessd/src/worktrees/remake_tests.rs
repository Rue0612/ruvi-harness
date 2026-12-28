//! Tests for making a worktree again.

use std::fs;

use super::super::tests::{Fixture, agent_refs, fixture, run_git};
use super::*;
use crate::chats::CHATS_DIR;
use crate::worktrees::{Identity, project_key};

fn store(fx: &Fixture) -> WorktreeStore {
    WorktreeStore::open(&fx.repo, &fx.data).unwrap()
}

#[test]
fn only_a_name_and_a_number_make_an_id() {
    for ok in ["claude-1", "codex-2-10"] {
        assert!(is_agent_id(ok), "{ok}");
    }
    let long = format!("{}-1", "x".repeat(MAX_AGENT_NAME_LEN + 1));
    for bad in [
        "",
        "claude",
        "-1",
        "claude-01",
        "claude-+1",
        "../a-1",
        &long,
    ] {
        assert!(!is_agent_id(bad), "{bad}");
    }
}

#[test]
fn a_worktree_that_is_there_is_not_touched() {
    let fx = fixture();
    let made = store(&fx).create("claude").unwrap();
    fs::write(made.path.join("a.txt"), "changed\n").unwrap();
    let (found, remade) = store(&fx)
        .get_or_remake(&made.id, || store(&fx).head())
        .unwrap();
    assert_eq!((found.path.clone(), remade), (made.path, false));
    let text = fs::read_to_string(found.path.join("a.txt")).unwrap();
    assert_eq!(text, "changed\n");
}

#[test]
fn without_worktree_and_branch_it_starts_at_the_project_of_today() {
    let fx = fixture();
    let made = store(&fx).create("claude").unwrap();
    store(&fx).remove(&made.id, true).unwrap();
    fs::write(fx.repo.join("a.txt"), "two\n").unwrap();
    run_git(&fx.repo, &["commit", "--quiet", "-am", "today"]);
    let (again, remade) = store(&fx)
        .get_or_remake(&made.id, || store(&fx).head())
        .unwrap();
    assert_eq!((&again, remade), (&made, true), "the same path and branch");
    let text = fs::read_to_string(again.path.join("a.txt")).unwrap();
    assert_eq!(text, "two\n");
}

#[test]
fn a_branch_that_is_left_keeps_its_work() {
    let fx = fixture();
    let made = store(&fx).create("claude").unwrap();
    fs::write(made.path.join("a.txt"), "work\n").unwrap();
    let identity = Identity {
        name: "t".to_owned(),
        email: "t@example.invalid".to_owned(),
    };
    store(&fx).checkpoint(&made.id, "work", &identity).unwrap();
    let tip = run_git(&fx.own(), &["rev-parse", &made.branch]);
    fs::remove_dir_all(&made.path).unwrap();
    let (again, remade) = store(&fx)
        .get_or_remake(&made.id, || store(&fx).head())
        .unwrap();
    assert!(remade);
    let text = fs::read_to_string(again.path.join("a.txt")).unwrap();
    assert_eq!(text, "work\n");
    assert_eq!(run_git(&fx.own(), &["rev-parse", &made.branch]), tip);
}

#[test]
fn a_new_agent_never_takes_the_id_of_a_saved_chat() {
    let fx = fixture();
    let chats = fx.data.join(CHATS_DIR).join(project_key(&fx.repo));
    fs::create_dir_all(chats.join("claude-1")).unwrap();
    assert_eq!(store(&fx).create("claude").unwrap().id, "claude-2");
    assert_eq!(agent_refs(&fx.own()), "ruvi/agent/claude-2");
}
