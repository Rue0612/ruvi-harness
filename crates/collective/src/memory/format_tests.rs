use std::fs;
use std::path::Path;

use super::*;

const V1_JSON: &str = r#"{"format":"collective-memory","version":1}"#;
const LOG_FILE: &str = "log.txt";

fn read_format(dir: &Path) -> String {
    fs::read_to_string(dir.join(FORMAT_FILE)).unwrap()
}

fn setup(content: &str) -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("memory");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join(FORMAT_FILE), content).unwrap();
    (root, dir)
}

fn append(dir: &Path, text: &str) -> Result<(), FormatError> {
    let path = dir.join(LOG_FILE);
    let mut old = fs::read_to_string(&path).unwrap_or_default();
    old.push_str(text);
    fs::write(path, old)?;
    Ok(())
}

fn step_a(dir: &Path) -> Result<(), FormatError> {
    append(dir, "a")
}

fn step_b(dir: &Path) -> Result<(), FormatError> {
    append(dir, "b")
}

fn step_fail(_: &Path) -> Result<(), FormatError> {
    Err(FormatError::Io(io::Error::other("boom")))
}

#[test]
fn fresh_dir_gets_exact_format_file() {
    // Verifies a missing memory dir is created and stamped with the current version.
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("memory");
    assert_eq!(ensure_format(&dir).unwrap(), FormatState::Created);
    assert_eq!(read_format(&dir), V1_JSON);
}

#[test]
fn current_version_is_a_noop() {
    // Verifies reading a current directory changes nothing and makes no backup.
    let (root, dir) = setup(V1_JSON);
    assert_eq!(ensure_format(&dir).unwrap(), FormatState::Current);
    assert_eq!(read_format(&dir), V1_JSON);
    assert!(!root.path().join("memory.v1.bak").exists());
}

#[test]
fn too_new_is_refused_and_untouched() {
    // Verifies a newer on-disk version is refused read-only, never rewritten.
    let newer = r#"{"format":"collective-memory","version":2}"#;
    let (root, dir) = setup(newer);
    let err = ensure_format(&dir).unwrap_err();
    assert!(matches!(
        err,
        FormatError::TooNew {
            found: 2,
            supported: 1
        }
    ));
    assert_eq!(read_format(&dir), newer);
    assert!(!root.path().join("memory.v2.bak").exists());
}

#[test]
fn invalid_files_are_refused() {
    // Verifies wrong name, version 0 and unknown fields all fail closed.
    let (_r, dir) = setup(r#"{"format":"other","version":1}"#);
    assert!(matches!(
        ensure_format(&dir),
        Err(FormatError::WrongName(_))
    ));
    let (_r, dir) = setup(r#"{"format":"collective-memory","version":0}"#);
    assert!(matches!(
        ensure_format(&dir),
        Err(FormatError::InvalidVersion)
    ));
    let (_r, dir) = setup(r#"{"format":"collective-memory","version":1,"x":1}"#);
    assert!(matches!(ensure_format(&dir), Err(FormatError::Json(_))));
}

#[test]
fn runner_applies_migrators_in_order_after_backup() {
    // Verifies older dirs are backed up first, migrated one step each in
    // order, and stamped with the target version.
    let (root, dir) = setup(V1_JSON);
    fs::write(dir.join("note.txt"), "source").unwrap();
    let state = ensure_format_with(&dir, &[step_a, step_b], 3).unwrap();
    assert_eq!(state, FormatState::Migrated { from: 1 });
    assert_eq!(fs::read_to_string(dir.join(LOG_FILE)).unwrap(), "ab");
    assert_eq!(
        read_format(&dir),
        r#"{"format":"collective-memory","version":3}"#
    );
    let backup = root.path().join("memory.v1.bak");
    assert_eq!(
        fs::read_to_string(backup.join("note.txt")).unwrap(),
        "source"
    );
    assert_eq!(
        fs::read_to_string(backup.join(FORMAT_FILE)).unwrap(),
        V1_JSON
    );
    assert!(!backup.join(LOG_FILE).exists(), "backup predates migration");
}

#[test]
fn failing_migrator_leaves_version_unchanged() {
    // Verifies a failed step never advances the version (backup remains).
    let (root, dir) = setup(V1_JSON);
    assert!(ensure_format_with(&dir, &[step_fail], 2).is_err());
    assert_eq!(read_format(&dir), V1_JSON);
    assert!(root.path().join("memory.v1.bak").exists());
}
