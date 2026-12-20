//! Reading untrusted `git status --porcelain=v2 -z` output.

use std::fmt::Write as _;

use super::status::{Change, MAX_CHANGED_PATHS, is_safe_relative, parse_status};

const OID: &str = "0123456789abcdef0123456789abcdef01234567";

fn change(path: &str, deleted: bool) -> Change {
    Change {
        path: path.to_owned(),
        deleted,
    }
}

/// Every entry kind yields its path; deletions and rename sources are
/// marked deleted; the list comes back sorted.
#[test]
fn reads_every_entry_kind() {
    let out = format!(
        "# branch.oid {OID}\0# branch.head main\0\
         1 .M N... 100644 100644 100644 {OID} {OID} src/lib.rs\0\
         1 .D N... 100644 100644 000000 {OID} {OID} src/gone.rs\0\
         2 R. N... 100644 100644 100644 {OID} {OID} R100 src/new name.rs\0src/old.rs\0\
         u UU N... 100644 100644 100644 100644 {OID} {OID} {OID} src/conflict.rs\0\
         ? notes/todo.md\0"
    );
    let status = parse_status(&out);
    assert_eq!(status.head.as_deref(), Some(OID));
    assert_eq!(
        status.changes,
        [
            change("notes/todo.md", false),
            change("src/conflict.rs", false),
            change("src/gone.rs", true),
            change("src/lib.rs", false),
            change("src/new name.rs", false),
            change("src/old.rs", true),
        ]
    );
    assert_eq!(status.refused, 0);
}

/// Paths that leave the worktree, and malformed entries, are refused, never
/// read.
#[test]
fn refuses_unsafe_and_malformed_entries() {
    let out = "? ../outside.rs\0? /etc/passwd\0? a/./b.rs\0\
               1 .M truncated entry\0! ignored.rs\0? ok.rs\0";
    let status = parse_status(out);
    assert_eq!(status.changes, [change("ok.rs", false)]);
    assert_eq!(status.refused, 5);
    assert!(!is_safe_relative(""));
}

/// An unborn branch and a malformed oid both read as no `HEAD`.
#[test]
fn head_must_be_an_object_id() {
    assert_eq!(parse_status("# branch.oid (initial)\0").head, None);
    assert_eq!(parse_status("# branch.oid xyz\0").head, None);
}

/// Past the cap, the rest is left out and the status says so.
#[test]
fn caps_the_number_of_changes() {
    let mut out = String::new();
    for n in 0..=MAX_CHANGED_PATHS {
        let _ = write!(out, "? f{n}.rs\0");
    }
    let status = parse_status(&out);
    assert_eq!(status.changes.len(), MAX_CHANGED_PATHS);
    assert!(status.truncated);
}
