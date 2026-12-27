//! Tests of which files the `.env` mask covers.

use std::os::unix::fs::{PermissionsExt, symlink};

use super::*;

fn write(root: &Path, rel: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "TOKEN=x\n").unwrap();
}

/// Secret files are found at any depth; templates, look-alike names and git's
/// own directory are left alone.
#[test]
fn finds_secret_files_at_any_depth() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for rel in [
        ".env",
        ".env.local",
        "api/.env",
        "api/deep/er/.env.production",
        ".env.example",
        "api/.env.SAMPLE",
        ".envrc",
        "api/.envrc",
        "api/.envrc.local",
        ".envrc.example",
        "api/.envrcs",
        "api/env",
        "api/.environment",
        ".git/.env",
    ] {
        write(root, rel);
    }
    fs::create_dir_all(root.join("py/.env/lib")).unwrap();
    let mut found: Vec<(String, bool)> = secret_env_files(root)
        .unwrap()
        .into_iter()
        .map(|(path, is_dir)| {
            let rel = path.strip_prefix(root).unwrap();
            (rel.to_str().unwrap().to_owned(), is_dir)
        })
        .collect();
    found.sort();
    let expected = [
        (".env", false),
        (".env.local", false),
        (".envrc", false),
        ("api/.env", false),
        ("api/.envrc", false),
        ("api/.envrc.local", false),
        ("api/deep/er/.env.production", false),
        ("py/.env", true),
    ];
    assert_eq!(found, expected.map(|(path, dir)| (path.to_owned(), dir)));
}

/// A top-level link is refused; a deeper one is skipped, and a link to a
/// directory is not followed.
#[test]
fn links_are_not_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("tree");
    write(tmp.path(), "outside/.env");
    write(&root, "api/main.rs");
    symlink("../.env", root.join("api/.env")).unwrap();
    symlink(tmp.path().join("outside"), root.join("linked")).unwrap();
    assert_eq!(secret_env_files(&root).unwrap(), Vec::new());
    symlink("api/main.rs", root.join(".env.local")).unwrap();
    assert!(matches!(
        secret_env_files(&root),
        Err(SandboxError::PathEscape(_))
    ));
}

/// A directory the scan cannot read stops the launch: an agent could reopen
/// it from inside.
#[test]
fn an_unreadable_directory_fails_closed() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "api/.env");
    let api = tmp.path().join("api");
    fs::set_permissions(&api, fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads it anyway, so the mask is found instead.
    let covered = secret_env_files(tmp.path()).map_or(true, |found| found.len() == 1);
    fs::set_permissions(&api, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(covered);
}
