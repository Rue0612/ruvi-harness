use super::*;

/// A `bwrap` made of a shell script, found through its own directory.
fn find_fake(script: &str) -> Option<Bubblewrap> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(BUBBLEWRAP_PROGRAM);
    // Written by another process: a file open for writing here could reach a
    // child of a parallel test, and then it cannot be run ("text file busy").
    let written = Command::new("/bin/sh")
        .args(["-c", "printf '#!/bin/sh\\n%s\\n' \"$1\" > \"$0\""])
        .arg(&path)
        .arg(script)
        .status()
        .unwrap();
    assert!(written.success());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    Bubblewrap::find(Some(dir.path().as_os_str()))
}

fn options(bubblewrap: &Bubblewrap) -> Vec<String> {
    bubblewrap
        .command()
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn user_namespaces_are_forbidden_when_bwrap_can() {
    assert_eq!(options(&find_fake("exit 0").unwrap()), NO_USER_NAMESPACES);
}

/// An old or setuid `bwrap` works without the option only.
#[test]
fn a_bwrap_that_refuses_the_option_runs_without_it() {
    let old = "case \"$*\" in *--disable-userns*) exit 1;; esac";
    assert_eq!(options(&find_fake(old).unwrap()), [""; 0]);
}

/// A failure that has nothing to do with the option must not drop it.
#[test]
fn a_bwrap_that_does_not_work_keeps_the_option() {
    assert_eq!(options(&find_fake("exit 1").unwrap()), NO_USER_NAMESPACES);
}

#[test]
fn no_bwrap_is_none() {
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(Bubblewrap::find(Some(empty.path().as_os_str())), None);
    assert_eq!(Bubblewrap::find(None), None);
}
