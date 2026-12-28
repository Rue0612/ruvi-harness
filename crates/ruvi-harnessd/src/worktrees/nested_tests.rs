//! Repositories inside an agent's worktree: the agent writes them, their
//! config included, so the daemon's git must never look into one.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::*;

const NESTED: &str = "vendor/nested";

fn run_git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?}: {stderr}");
}

fn repository(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    run_git(dir, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(dir.join("file.txt"), "base\n").unwrap();
    run_git(dir, &["add", "--all"]);
    run_git(dir, &["commit", "--quiet", "-m", "init"]);
}

/// A repository whose own config runs a program that leaves `marker` behind
/// as soon as git compares its files. Its file keeps the size it has in the
/// index: git skips the comparison when the size already differs.
fn trapped_repository(dir: &Path, marker: &Path) {
    repository(dir);
    std::fs::write(dir.join(".gitattributes"), "* filter=trap\n").unwrap();
    let program = format!("touch '{}'; cat", marker.display());
    run_git(dir, &["config", "filter.trap.clean", &program]);
    std::fs::write(dir.join("file.txt"), "text\n").unwrap();
}

struct Fixture {
    _tmp: tempfile::TempDir,
    store: WorktreeStore,
    worktree: AgentWorktree,
    marker: PathBuf,
    identity: Identity,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("project");
    repository(&repo);
    let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
    let worktree = store.create("claude").unwrap();
    Fixture {
        marker: tmp.path().join("ran"),
        _tmp: tmp,
        store,
        worktree,
        identity: Identity {
            name: "agent".into(),
            email: "agent@example.invalid".into(),
        },
    }
}

#[test]
fn checkpoints_never_look_into_a_nested_repository() {
    let f = fixture();
    let id = &f.worktree.id;
    let nested = f.worktree.path.join(NESTED);
    trapped_repository(&nested, &f.marker);

    // The first checkpoint records the nested repository as an entry of the
    // index, which later calls would follow.
    let checkpoint = |message| f.store.checkpoint(id, message, &f.identity).unwrap();
    assert!(checkpoint("first").is_some());
    std::fs::write(nested.join("file.txt"), "more\n").unwrap();
    assert!(checkpoint("only the nested repository changed").is_none());
    assert!(!f.marker.exists(), "status ran its program");

    std::fs::write(f.worktree.path.join("file.txt"), "agent\n").unwrap();
    std::fs::write(nested.join("file.txt"), "last\n").unwrap();
    assert!(checkpoint("both changed").is_some());
    assert!(!f.marker.exists(), "add or commit ran its program");

    assert!(
        matches!(f.store.remove(id, false), Err(WorktreeError::Dirty(_))),
        "its files are in no commit, so removing it would lose them"
    );
    f.store.remove(id, true).unwrap();
    assert!(!f.marker.exists(), "remove ran its program");
}

/// One of them adds the repository while the others look for what to leave out.
#[test]
fn checkpoints_at_once_never_look_into_a_nested_repository() {
    let f = fixture();
    let root = &f.worktree.path;
    for number in 0..5 {
        let nested = root.join(format!("nested-{number}"));
        trapped_repository(&nested, &f.marker);
        std::thread::scope(|scope| {
            let save = || f.store.checkpoint(&f.worktree.id, "m", &f.identity);
            for one in [(); 4].map(|()| scope.spawn(save)) {
                one.join().unwrap().unwrap();
            }
        });
        std::fs::write(nested.join("file.txt"), "more\n").unwrap();
    }
    assert!(!f.marker.exists());
}

#[test]
fn a_checkpoint_needs_a_message_and_no_open_merge() {
    let f = fixture();
    let id = &f.worktree.id;
    std::fs::write(f.worktree.path.join("file.txt"), "agent\n").unwrap();
    assert!(f.store.checkpoint(id, " ", &f.identity).is_err());
    let tip = f.store.tip(&f.worktree.path).unwrap();
    let merge = f
        .store
        .git_dir_of(&f.worktree)
        .unwrap()
        .join(super::checkpoint::MERGE_FILE);
    std::fs::write(&merge, format!("{tip}\n")).unwrap();
    assert!(f.store.checkpoint(id, "m", &f.identity).is_err());
    std::fs::remove_file(merge).unwrap();
    assert!(f.store.checkpoint(id, "m", &f.identity).unwrap().is_some());
}

/// The agent took its changes back after they were added.
#[test]
fn a_checkpoint_of_nothing_never_looks_into_a_nested_repository() {
    let f = fixture();
    let id = &f.worktree.id;
    let nested = f.worktree.path.join(NESTED);
    trapped_repository(&nested, &f.marker);
    f.store.checkpoint(id, "m", &f.identity).unwrap();
    let tip = f.store.tip(&f.worktree.path).unwrap();

    let file = f.worktree.path.join("file.txt");
    std::fs::write(&file, "agent\n").unwrap();
    let git = f.store.worktree_git(&f.worktree).unwrap();
    git.run(&["add", "--", "file.txt"]).unwrap();
    std::fs::write(&file, "base\n").unwrap();
    std::fs::write(nested.join("file.txt"), "more\n").unwrap();

    let made = f.store.checkpoint(id, "m", &f.identity).unwrap();
    assert!(made.is_none());
    assert_eq!(f.store.tip(&f.worktree.path).unwrap(), tip);
    assert!(!f.marker.exists());
}

/// The files are added a second time then, with the repository already known.
#[test]
fn a_closed_file_makes_no_checkpoint_look_into_a_nested_repository() {
    use std::os::unix::fs::PermissionsExt as _;

    let f = fixture();
    trapped_repository(&f.worktree.path.join(NESTED), &f.marker);
    let closed = f.worktree.path.join("closed");
    std::fs::write(&closed, "x").unwrap();
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
    let made = f.store.checkpoint(&f.worktree.id, "m", &f.identity);
    assert!(made.unwrap().is_some());
    assert!(!f.marker.exists());
}

#[test]
fn a_config_that_follows_submodules_is_ignored() {
    let f = fixture();
    run_git(
        f.store.repo_root(),
        &["config", "submodule.recurse", "true"],
    );
    run_git(
        f.store.repo_root(),
        &["config", "diff.ignoreSubmodules", "none"],
    );
    let nested = f.worktree.path.join(NESTED);
    trapped_repository(&nested, &f.marker);

    for text in ["text\n", "more\n"] {
        std::fs::write(f.worktree.path.join("file.txt"), text).unwrap();
        std::fs::write(nested.join("file.txt"), text).unwrap();
        f.store
            .checkpoint(&f.worktree.id, text.trim(), &f.identity)
            .unwrap();
    }
    let tip = f.store.tip(&f.worktree.path).unwrap();
    f.store
        .prepare_scratch(&f.worktree.path, &format!("{tip}~1"), None)
        .unwrap();
    assert!(!f.marker.exists());
}
