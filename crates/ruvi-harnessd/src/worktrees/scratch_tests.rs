//! Scratch worktrees for proofs, on real git repositories.

use std::path::Path;
use std::process::Command;

use super::WorktreeStore;
use super::scratch::Overlay;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn commit(repo: &Path, files: &[(&str, Option<&str>)]) -> String {
    for (path, text) in files {
        let file = repo.join(path);
        match text {
            Some(text) => {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, text).unwrap();
            }
            None => std::fs::remove_file(&file).unwrap(),
        }
    }
    git(repo, &["add", "--all"]);
    git(repo, &["commit", "--quiet", "-m", "c"]);
    git(repo, &["rev-parse", "HEAD"])
}

/// The red checkout is the base commit with only the overlay's paths taken
/// from the head, removed paths gone, and nothing left from earlier runs;
/// the second call reuses the same worktree.
#[test]
fn scratch_takes_only_overlay_paths_and_is_reused() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    let base = commit(
        &repo,
        &[
            ("src/lib.rs", Some("old")),
            ("src/old_tests.rs", Some("gone")),
        ],
    );
    let head = commit(
        &repo,
        &[
            ("src/lib.rs", Some("new")),
            ("src/lib_tests.rs", Some("test")),
            ("src/old_tests.rs", None),
            ("[ab].rs", Some("glob")),
        ],
    );
    let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
    let dir = tmp.path().join("data/proofs/a-1/red");
    let take = vec!["src/lib_tests.rs".to_owned(), "[ab].rs".to_owned()];
    let remove = vec!["src/old_tests.rs".to_owned()];
    let overlay = Overlay {
        from: &head,
        take: &take,
        remove: &remove,
    };
    store.prepare_scratch(&dir, &base, Some(&overlay)).unwrap();
    let read = |p: &str| std::fs::read_to_string(dir.join(p)).ok();
    assert_eq!(read("src/lib.rs").as_deref(), Some("old"));
    assert_eq!(read("src/lib_tests.rs").as_deref(), Some("test"));
    assert_eq!(read("[ab].rs").as_deref(), Some("glob"));
    assert_eq!(read("src/old_tests.rs"), None);

    std::fs::write(dir.join("leftover"), "x").unwrap();
    store.prepare_scratch(&dir, &head, None).unwrap();
    assert_eq!(read("src/lib.rs").as_deref(), Some("new"));
    assert_eq!(read("leftover"), None);
    assert_eq!(
        git(store.common_dir(), &["worktree", "list"])
            .lines()
            .count(),
        2
    );

    store.remove_scratch(&dir).unwrap();
    assert!(!dir.exists());
    assert_eq!(
        git(store.common_dir(), &["worktree", "list"])
            .lines()
            .count(),
        1
    );
}

/// A scratch worktree has no branch, so it is never listed as an agent.
#[test]
fn scratch_is_not_an_agent_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    let base = commit(&repo, &[("a.txt", Some("a"))]);
    let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
    store
        .prepare_scratch(&tmp.path().join("data/proofs/x/head"), &base, None)
        .unwrap();
    assert_eq!(store.list().unwrap(), Vec::new());
}

/// A file is written at a new path, over a directory, and in the place of a
/// linked parent, never through the link.
#[cfg(unix)]
#[test]
fn a_file_is_put_where_other_things_are() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::os::unix::fs::symlink(&outside, repo.join("linked")).unwrap();
    let head = commit(&repo, &[("taken.rs/in.rs", Some("x"))]);
    let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
    let dir = tmp.path().join("scratch/tree");
    store.prepare_scratch(&dir, &head, None).unwrap();
    let staging = tmp.path().join("scratch/code");
    for path in ["tests/new.rs", "taken.rs", "linked/new.rs"] {
        store.write_scratch(&dir, path, "code", &staging).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(path)).unwrap(), "code");
    }
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
}
