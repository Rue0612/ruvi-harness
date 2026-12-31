//! Where the ignore rules from outside the project come from.

use std::path::Path;
use std::process::Command;

use super::super::tests::fixture;
use super::super::{WorktreeError, WorktreeStore};
use super::{EXCLUDES_FILE, MAX_RULES, from_ruvi, last_of_the_user, read_rules, seen};
use crate::git::GitError;
use crate::git::tests::{pipe, soon};

#[test]
fn a_service_takes_the_rules_for_every_project_only_from_ruvi() {
    let dir = tempfile::tempdir().unwrap();
    let rules = dir.path().join("ignore");
    let from = |file: &Path| from_ruvi(Some(file.as_os_str().to_owned()));
    // The home is not in the sandbox: with no file from Ruvi, what only those
    // rules name would get into the copy.
    let err = from_ruvi(None).unwrap_err().to_string();
    assert!(err.contains("RUVI_SERVICE_IGNORE"), "{err}");
    assert!(from(Path::new("")).is_err());
    assert!(from(&rules).is_err(), "it names no file");
    assert!(from(Path::new("ignore")).is_err(), "relative");
    std::fs::write(&rules, "secret-notes\n").unwrap();
    assert_eq!(from(&rules).unwrap(), rules);
}

#[test]
fn a_file_the_project_names_counts_from_its_top_and_must_be_seen() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("project");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let mut git = Command::new("git");
        assert!(
            git.arg("-C")
                .arg(&repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    };
    git(&["init", "--quiet"]);
    git(&["config", EXCLUDES_FILE, "my-rules"]);
    std::fs::write(repo.join("my-rules"), "secret-notes\n").unwrap();
    let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
    assert_eq!(store.ignore_rules().unwrap(), b"secret-notes\n");
    let file = store.ignore_file().unwrap().unwrap();
    assert!(seen(file.clone()).is_ok());
    std::fs::remove_file(&file).unwrap();
    let err = seen(file).unwrap_err().to_string();
    assert!(err.contains("my-rules"), "{err}");
    // As for git, no name is no file.
    git(&["config", EXCLUDES_FILE, ""]);
    let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
    assert!(store.ignore_file().unwrap().is_none());
}

#[test]
fn only_a_file_that_ends_is_read_for_rules() {
    let dir = tempfile::tempdir().unwrap();
    let pipe = dir.path().join("pipe");
    assert!(
        Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    let err = read_rules(&pipe).unwrap_err().to_string();
    assert!(err.contains("is not a file"), "{err}");
    let endless = dir.path().join("endless");
    std::os::unix::fs::symlink("/dev/zero", &endless).unwrap();
    assert!(read_rules(&endless).is_err());
    let large = dir.path().join("large");
    let file = std::fs::File::create(&large).unwrap();
    file.set_len(MAX_RULES + 1).unwrap();
    let err = read_rules(&large).unwrap_err().to_string();
    assert!(err.contains("too large"), "{err}");
    file.set_len(MAX_RULES).unwrap();
    assert!(read_rules(&large).is_ok());
    assert_eq!(read_rules(&dir.path().join("none")).unwrap(), b"");
}

#[test]
fn the_null_device_says_there_are_no_rules() {
    let null = Path::new("/dev/null");
    assert_eq!(read_rules(null).unwrap(), b"");
    assert!(seen(null.to_path_buf()).is_ok());
    assert!(seen("/dev/zero".into()).is_err());
}

#[test]
fn the_rules_for_every_project_are_not_the_projects_own() {
    let listed = b"system\0/etc/a\0global\0/home/b\0local\0/project/c\0";
    assert_eq!(last_of_the_user(listed).unwrap(), Path::new("/home/b"));
    let listed = b"system\0/etc/a\0worktree\0/project/c\0";
    assert_eq!(last_of_the_user(listed).unwrap(), Path::new("/etc/a"));
    assert!(last_of_the_user(b"local\0/project/c\0").is_none());
    assert!(last_of_the_user(b"").is_none());
}

/// Why: with the user's rules in place of the project's, a file that is never
/// committed would be copied.
#[test]
fn a_git_that_is_stopped_does_not_say_that_the_project_names_no_file() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    pipe(&f.repo.join(".git/config"));
    let rules = soon(|| store.ignore_file());
    assert!(matches!(
        rules,
        Err(WorktreeError::Git(GitError::Late { .. }))
    ));
    // The same for what the harness's own repository says of the project.
    pipe(&f.own().join("config"));
    let config = f.repo.join(".git/config");
    std::fs::remove_file(&config).unwrap();
    std::fs::write(&config, "").unwrap();
    let rules = soon(|| store.ignore_file());
    assert!(matches!(
        rules,
        Err(WorktreeError::Git(GitError::Late { .. }))
    ));
    // Nor is the project taken for none.
    pipe(&config);
    let opened = soon(|| WorktreeStore::open(&f.repo, &f.data));
    let err = opened.err().unwrap();
    assert!(
        matches!(err, WorktreeError::Git(GitError::Late { .. })),
        "{err}"
    );
}
