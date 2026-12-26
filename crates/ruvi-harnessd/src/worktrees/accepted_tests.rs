//! The reference that keeps accepted code, on real git repositories.

use std::path::Path;
use std::process::Command;

use super::super::WorktreeStore;
use super::ACCEPTED_REF;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// One commit is kept, outside the branches and the log, and nothing is
/// left once it says no more than `HEAD`.
#[test]
fn the_kept_commit_is_no_branch_and_goes_away() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    git(&repo, &["commit", "--quiet", "--allow-empty", "-m", "base"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
    assert_eq!(store.head().unwrap(), head);
    assert_eq!(store.accepted().unwrap(), None);

    std::fs::write(repo.join("a"), "a").unwrap();
    git(&repo, &["add", "a"]);
    let tree = git(&repo, &["write-tree"]);
    let made = git(&repo, &["commit-tree", "-p", &head, "-m", "x", &tree]);
    store.keep_accepted(&made).unwrap();
    let kept = store.accepted().unwrap().unwrap();
    assert_eq!((kept.commit.as_str(), kept.fork.as_str()), (&*made, &*head));
    let branches = git(&repo, &["branch", "--all", "--format=%(refname)"]);
    assert_eq!(branches, "refs/heads/main");
    assert_eq!(git(&repo, &["log", "--format=%H"]), head);

    // The same tree as `HEAD`: nothing to keep.
    let same = git(&repo, &["rev-parse", "HEAD^{tree}"]);
    let same = git(&repo, &["commit-tree", "-p", &head, "-m", "x", &same]);
    store.keep_accepted(&same).unwrap();
    assert_eq!(store.accepted().unwrap(), None);
    assert_eq!(git(&repo, &["for-each-ref", ACCEPTED_REF]), "");
}
