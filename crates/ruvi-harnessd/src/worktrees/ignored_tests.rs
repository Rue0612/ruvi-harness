//! Where the ignore rules from outside the project come from.

use std::path::Path;
use std::process::Command;

use super::super::WorktreeStore;
use super::{EXCLUDES_FILE, MAX_RULES, from_ruvi, read_rules, seen};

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
