//! What a project can leave in Git's way, and what a call that is stopped for
//! it means.

use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use super::{Git, GitError, repo_root_and_common_dir};
use crate::git_run::{LIMITS, Late, Limits};
use crate::test_agent::git;

/// Enough for Git to answer about a small project.
const SHORT: Limits = Limits {
    still: Duration::from_secs(1),
    whole: Duration::from_secs(60),
    look: Duration::from_millis(100),
};

std::thread_local! {
    static NOW: Cell<Limits> = const { Cell::new(LIMITS) };
}

/// The limits of the calls of this thread.
pub(super) fn limits() -> Limits {
    NOW.get()
}

/// Runs `then`, in which this thread's calls may not be still for long.
pub(crate) fn soon<T>(then: impl FnOnce() -> T) -> T {
    NOW.set(SHORT);
    let answer = then();
    NOW.set(LIMITS);
    answer
}

/// Puts a pipe at `path`, in place of the file there. Nobody writes in it, so
/// whoever reads it waits for ever.
pub(crate) fn pipe(path: &Path) {
    let _ = fs::remove_file(path);
    let made = Command::new("mkfifo").arg(path).status().unwrap();
    assert!(made.success());
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "--quiet"]);
    dir
}

fn too_long(answer: &Result<String, GitError>) -> bool {
    matches!(
        answer,
        Err(GitError::Late {
            why: Late::Still,
            ..
        })
    )
}

#[test]
fn a_config_that_never_ends_is_not_waited_for() {
    let dir = project();
    let config = dir.path().join(".git/config");
    pipe(&config);
    let asked = soon(|| Git::in_dir(dir.path()).run(&["rev-parse", "HEAD"]));
    assert!(too_long(&asked));
}

#[test]
fn a_stopped_call_leaves_no_lock() {
    let dir = project();
    fs::write(dir.path().join("a.txt"), "work").unwrap();
    pipe(&dir.path().join(".gitignore"));
    let git = Git::in_dir(dir.path());
    assert!(too_long(&soon(|| git.run(&["add", "--all"]))));
    assert!(!dir.path().join(".git/index.lock").exists());
    // And the next one works, with the file still there.
    fs::remove_file(dir.path().join(".gitignore")).unwrap();
    git.run(&["add", "--all"]).unwrap();
    assert_eq!(git.run(&["ls-files"]).unwrap(), "a.txt");
}

#[test]
fn the_error_says_what_was_wrong() {
    let late = |why| {
        let command = "add".to_owned();
        GitError::Late { command, why }.to_string()
    };
    let still = "git add was stopped: it did nothing for 5 minutes";
    assert_eq!(late(Late::Still), still);
    let long = "git add was stopped: it did not end in 60 minutes";
    assert_eq!(late(Late::Long), long);
}

#[test]
fn repo_root_and_common_dir_distinguishes_normal_bare_and_non_repos() {
    let dir = project();
    let subdir = dir.path().join("nested");
    fs::create_dir(&subdir).unwrap();
    let canon_root = dir.path().canonicalize().unwrap();
    let canon_common = canon_root.join(".git");

    let (root_canon, common_canon) = repo_root_and_common_dir(&subdir, true).unwrap().unwrap();
    assert_eq!(root_canon, canon_root);
    assert_eq!(common_canon, canon_common);

    let (root_raw, common_raw) = repo_root_and_common_dir(&subdir, false).unwrap().unwrap();
    assert_eq!(root_raw.canonicalize().unwrap(), canon_root);
    assert_eq!(common_raw.canonicalize().unwrap(), canon_common);

    let bare = tempfile::tempdir().unwrap();
    git(bare.path(), &["init", "--quiet", "--bare"]);
    assert_eq!(repo_root_and_common_dir(bare.path(), false).unwrap(), None);
    assert_eq!(repo_root_and_common_dir(bare.path(), true).unwrap(), None);

    let not_repo = tempfile::tempdir().unwrap();
    assert!(matches!(
        repo_root_and_common_dir(not_repo.path(), false),
        Err(GitError::Failed { .. })
    ));
}
