use std::fs;
use std::os::unix::fs::symlink;
use std::process::Command;

use super::*;

#[test]
fn a_path_is_a_text_a_directory_or_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("sub/dir")).unwrap();
    fs::write(root.join("sub/a.sh"), "echo\n").unwrap();
    let look = |path: &str| look(root, path).unwrap();
    assert_eq!(look("sub/a.sh"), Named::File("echo\n".to_owned()));
    assert_eq!(look("sub/dir"), Named::Directory);
    for missing in ["b", "b/c", "sub/a.sh/c", &"n".repeat(300)] {
        assert_eq!(look(missing), Named::Missing, "{missing}");
    }
}

/// The agent can put a link there at any moment. What it leads to is never
/// read: it could be a file of the user's.
#[test]
fn no_link_is_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, outside) = (tmp.path().join("worktree"), tmp.path().join("outside"));
    for dir in [&root, &outside] {
        fs::create_dir(dir).unwrap();
        fs::write(dir.join("key"), "secret").unwrap();
    }
    symlink(outside.join("key"), root.join("file")).unwrap();
    symlink(&outside, root.join("dir")).unwrap();
    symlink("key", root.join("inside")).unwrap();
    symlink("nowhere", root.join("broken")).unwrap();
    for path in ["file", "dir", "dir/key", "inside", "broken"] {
        assert!(matches!(look(&root, path), Err(FileError::Link)), "{path}");
    }
}

#[test]
fn only_a_text_the_user_can_read_is_a_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let made = Command::new("mkfifo").arg(root.join("pipe")).status();
    assert!(made.unwrap().success());
    assert!(matches!(look(root, "pipe"), Err(FileError::NotPlain)));
    for (name, bytes) in [("binary", &b"\x7fELF\xff"[..]), ("nul", b"a\0b")] {
        fs::write(root.join(name), bytes).unwrap();
        assert!(
            matches!(look(root, name), Err(FileError::NotText)),
            "{name}"
        );
    }
    let most = usize::try_from(MAX_FILE_BYTES).unwrap();
    fs::write(root.join("big"), "a".repeat(most)).unwrap();
    assert!(look(root, "big").is_ok());
    fs::write(root.join("big"), "a".repeat(most + 1)).unwrap();
    assert!(matches!(look(root, "big"), Err(FileError::TooBig)));
}
