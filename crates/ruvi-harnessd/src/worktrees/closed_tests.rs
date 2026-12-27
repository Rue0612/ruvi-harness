//! Root can read everything, so these prove nothing when it runs them.

use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::Path;

use super::super::tests::{Fixture, fixture, run_git};
use super::super::{AgentWorktree, Identity, WorktreeError, WorktreeStore};
use super::*;

fn set(path: &Path, mode: u32) {
    fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

fn mode_of(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// An agent with work in a new directory and in one of the project, both
/// closed with `mode`.
fn closed_agent(mode: u32) -> (Fixture, WorktreeStore, AgentWorktree) {
    let fx = fixture();
    fs::create_dir(fx.repo.join("src")).unwrap();
    fs::write(fx.repo.join("src/t.txt"), "one\n").unwrap();
    run_git(&fx.repo, &["add", "--all"]);
    run_git(&fx.repo, &["commit", "--quiet", "-m", "src"]);
    let store = WorktreeStore::open(&fx.repo, &fx.data).unwrap();
    let agent = store.create("claude").unwrap();
    fs::write(agent.path.join("src/t.txt"), "work\n").unwrap();
    fs::create_dir(agent.path.join("new")).unwrap();
    fs::write(agent.path.join("new/file"), "work\n").unwrap();
    for name in ["src", "new"] {
        set(&agent.path.join(name), mode);
    }
    (fx, store, agent)
}

#[test]
fn work_in_a_closed_directory_is_not_removed() {
    for mode in [0o000, 0o444, 0o300] {
        let (_fx, store, agent) = closed_agent(mode);
        let removed = store.remove(&agent.id, false);
        assert!(matches!(removed, Err(WorktreeError::Dirty(_))), "{mode:o}");
        assert!(store.clean(&agent).is_err());
        let text = fs::read_to_string(agent.path.join("new/file")).unwrap();
        assert_eq!(text, "work\n");
    }
}

#[test]
fn work_in_a_closed_directory_is_committed() {
    for mode in [0o000, 0o444, 0o300] {
        let (fx, store, agent) = closed_agent(mode);
        let identity = Identity {
            name: "t".to_owned(),
            email: "t@example.invalid".to_owned(),
        };
        assert!(
            store
                .checkpoint(&agent.id, "m", &identity)
                .unwrap()
                .is_some()
        );
        for file in ["src/t.txt", "new/file"] {
            let name = format!("{}:{file}", agent.branch);
            assert_eq!(run_git(&fx.repo, &["show", &name]), "work", "{mode:o}");
        }
    }
}

#[test]
fn only_what_is_in_the_directory_is_opened() {
    let tmp = tempfile::tempdir().unwrap();
    let (outside, dir) = (tmp.path().join("outside"), tmp.path().join("dir"));
    fs::create_dir_all(dir.join("a/b")).unwrap();
    fs::create_dir(&outside).unwrap();
    for file in [outside.join("file"), dir.join("a/b/file")] {
        fs::write(&file, "x").unwrap();
        set(&file, 0o100);
    }
    set(&outside, 0o500);
    symlink(&outside, dir.join("a/b/link")).unwrap();
    symlink(outside.join("file"), dir.join("a/file")).unwrap();
    symlink(&outside, tmp.path().join("top")).unwrap();
    for closed in [dir.join("a/b"), dir.join("a"), dir.clone()] {
        set(&closed, 0o000);
    }

    open(&dir).unwrap();
    open(&tmp.path().join("top")).unwrap();

    assert_eq!(mode_of(&dir.join("a/b")), 0o700);
    assert_eq!(mode_of(&dir.join("a/b/file")), 0o700);
    assert_eq!(mode_of(&outside), 0o500);
    set(&outside, 0o700);
    assert_eq!(mode_of(&outside.join("file")), 0o100);
}

/// The link can't be deleted, and what it leads to is not touched.
#[test]
fn a_link_that_can_not_be_deleted_is_not_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let (outside, base) = (tmp.path().join("outside"), tmp.path().join("base"));
    fs::create_dir_all(outside.join("in")).unwrap();
    fs::create_dir(&base).unwrap();
    set(&outside.join("in"), 0o750);
    set(&outside, 0o750);
    symlink(&outside, base.join("link")).unwrap();
    set(&base, 0o500);
    let _ = delete(&base.join("link"));
    set(&base, 0o700);
    assert_eq!(mode_of(&outside), 0o750);
    assert_eq!(mode_of(&outside.join("in")), 0o750);
}
