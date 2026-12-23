//! Projects whose own Git config names a program: the harness runs no git
//! command there.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::*;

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

struct Fixture {
    tmp: tempfile::TempDir,
    repo: PathBuf,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("project");
    std::fs::create_dir_all(&repo).unwrap();
    run_git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join(".gitattributes"), "* filter=probe\n").unwrap();
    std::fs::write(repo.join("file.txt"), "base\n").unwrap();
    run_git(&repo, &["add", "--all"]);
    run_git(&repo, &["commit", "--quiet", "-m", "init"]);
    Fixture { tmp, repo }
}

impl Fixture {
    fn open(&self) -> Result<WorktreeStore, WorktreeError> {
        WorktreeStore::open(&self.repo, &self.tmp.path().join("data"))
    }

    /// A program that leaves [`Fixture::marker`] behind.
    fn program(&self) -> String {
        format!("touch '{}'; cat", self.marker().display())
    }

    fn marker(&self) -> PathBuf {
        self.tmp.path().join("ran")
    }
}

fn identity() -> Identity {
    Identity {
        name: "agent".into(),
        email: "agent@example.invalid".into(),
    }
}

#[test]
fn no_agent_starts_where_the_config_names_a_program() {
    for key in ["filter.probe.smudge", "gpg.program", "include.path"] {
        let f = fixture();
        run_git(&f.repo, &["config", key, &f.program()]);
        let refused = f.open().and_then(|store| store.create("claude"));
        let message = refused.expect_err(key).to_string();
        assert!(message.contains(key), "{message}");
        assert!(!f.marker().exists(), "{key} ran");
    }
}

#[test]
fn a_program_added_later_stops_checkpoints_and_removal() {
    let f = fixture();
    let store = f.open().unwrap();
    let worktree = store.create("claude").unwrap();
    std::fs::write(worktree.path.join("file.txt"), "text\n").unwrap();
    run_git(&f.repo, &["config", "filter.probe.clean", &f.program()]);

    for message in [
        store
            .checkpoint(&worktree.id, "m", &identity())
            .unwrap_err(),
        store.remove(&worktree.id, true).unwrap_err(),
        store.list().unwrap_err(),
    ]
    .map(|err| err.to_string())
    {
        assert!(message.contains("filter.probe.clean"), "{message}");
    }
    assert!(!f.marker().exists());

    run_git(&f.repo, &["config", "--unset", "filter.probe.clean"]);
    assert!(
        store
            .checkpoint(&worktree.id, "m", &identity())
            .unwrap()
            .is_some()
    );
}

#[test]
fn the_config_of_one_worktree_counts_too() {
    let f = fixture();
    let store = f.open().unwrap();
    let worktree = store.create("claude").unwrap();
    std::fs::write(worktree.path.join("file.txt"), "text\n").unwrap();
    run_git(&f.repo, &["config", "extensions.worktreeConfig", "true"]);
    run_git(
        &worktree.path,
        &["config", "--worktree", "filter.probe.clean", &f.program()],
    );
    let refused = store.checkpoint(&worktree.id, "m", &identity());
    assert!(refused.unwrap_err().to_string().contains("filter.probe"));
    assert!(!f.marker().exists());
}

#[test]
fn git_lfs_is_refused_by_name() {
    let f = fixture();
    run_git(&f.repo, &["config", "lfs.repositoryformatversion", "0"]);
    let message = f.open().unwrap_err().to_string();
    assert!(message.contains("Git LFS"), "{message}");
}

#[test]
fn an_ordinary_config_works() {
    let f = fixture();
    for (key, value) in [
        ("remote.origin.url", "https://example.invalid/r.git"),
        ("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"),
        ("branch.main.merge", "refs/heads/main"),
        ("user.email", "t@example.invalid"),
        ("core.hooksPath", ".husky/_"),
        ("core.fsmonitor", "true"),
        ("alias.st", "!git status"),
        ("pull.rebase", "true"),
        ("pager.log", "false"),
        ("credential.helper", ""),
    ] {
        run_git(&f.repo, &["config", key, value]);
    }
    let store = f.open().unwrap();
    let worktree = store.create("claude").unwrap();
    std::fs::write(worktree.path.join("file.txt"), "text\n").unwrap();
    assert!(
        store
            .checkpoint(&worktree.id, "m", &identity())
            .unwrap()
            .is_some()
    );
}
