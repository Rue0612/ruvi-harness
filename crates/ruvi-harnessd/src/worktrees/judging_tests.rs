//! A judging test on top of a commit, on a real git repository.

use std::path::Path;
use std::process::Command;

use super::super::{Identity, WorktreeStore};

const TEST: (&str, &str) = ("tests/a.rs", "#[test]\nfn a() {}\n");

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
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

/// The files of a commit that has `left` and the test on top.
fn files_with_test(left: &str) -> (String, String) {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let file = repo.join(left);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, "").unwrap();
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    git(&repo, &["add", "--all"]);
    git(&repo, &["commit", "--quiet", "-m", "work"]);
    let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
    let (work, index) = (store.head().unwrap(), tmp.path().join("index"));

    let identity = Identity {
        name: "t".to_owned(),
        email: "t@example.invalid".to_owned(),
    };
    let with = store.with_test(index, &work, TEST, &identity).unwrap();
    assert!(store.has_text(&with, TEST.0, TEST.1));
    assert!(!store.has_text(&work, TEST.0, TEST.1));
    assert_eq!(store.head().unwrap(), work, "it is on no branch");
    assert_eq!(store.on_the_way(&with, &work).unwrap(), work);
    let files = git(store.common_dir(), &["ls-tree", "-r", "--name-only", &with]);
    (
        files,
        git(store.common_dir(), &["show", &format!("{with}:{}", TEST.0)]),
    )
}

#[test]
fn the_test_goes_where_the_agent_had_an_empty_file() {
    let (files, text) = files_with_test("tests/a.rs");
    assert_eq!((files.as_str(), text.as_str()), (TEST.0, TEST.1.trim_end()));
}

#[test]
fn the_test_replaces_a_directory_the_agent_left_there() {
    assert_eq!(files_with_test("tests/a.rs/b.rs").0, TEST.0);
}

#[test]
fn the_test_replaces_a_file_where_its_directory_goes() {
    assert_eq!(files_with_test("tests").0, TEST.0);
}
