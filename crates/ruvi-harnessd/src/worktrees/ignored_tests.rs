//! Where the ignore rules from outside the project come from.

use std::path::Path;
use std::process::Command;

use super::super::WorktreeStore;
use super::{EXCLUDES_FILE, from_ruvi, seen};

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
    assert_eq!(store.ignore_rules().unwrap(), "secret-notes\n");
    let file = store.ignore_file().unwrap().unwrap();
    assert!(seen(file.clone()).is_ok());
    std::fs::remove_file(&file).unwrap();
    let err = seen(file).unwrap_err().to_string();
    assert!(err.contains("my-rules"), "{err}");
}
