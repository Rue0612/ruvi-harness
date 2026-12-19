//! The fingerprint changes with `HEAD` and with every changed byte, and is
//! withheld whenever the worktree cannot be fully described.

use super::fingerprint::{Content, Fingerprint, MAX_FINGERPRINT_FILE_BYTES};
use super::status::{Change, WorktreeStatus};

fn status(head: Option<&str>, paths: &[(&str, bool)]) -> WorktreeStatus {
    WorktreeStatus {
        head: head.map(str::to_owned),
        changes: paths
            .iter()
            .map(|&(path, deleted)| Change {
                path: path.to_owned(),
                deleted,
            })
            .collect(),
        ..WorktreeStatus::default()
    }
}

/// Same input, same fingerprint; any change to HEAD, content or a deletion
/// gives another one.
#[test]
fn follows_head_content_and_deletion() {
    let one = status(Some("a"), &[("src/lib.rs", false)]);
    let base = Fingerprint::of(&one, &[Content::Bytes(b"fn a() {}")]);
    assert!(base.is_some());
    assert_eq!(base, Fingerprint::of(&one, &[Content::Bytes(b"fn a() {}")]));
    assert_ne!(base, Fingerprint::of(&one, &[Content::Bytes(b"fn b() {}")]));
    let other_head = status(Some("b"), &[("src/lib.rs", false)]);
    assert_ne!(
        base,
        Fingerprint::of(&other_head, &[Content::Bytes(b"fn a() {}")])
    );
    let gone = status(Some("a"), &[("src/lib.rs", true)]);
    assert_ne!(base, Fingerprint::of(&gone, &[Content::Deleted]));
}

/// Path and content are framed, so moving bytes between them changes the
/// fingerprint.
#[test]
fn path_and_content_do_not_run_together() {
    let a = Fingerprint::of(&status(None, &[("ab", false)]), &[Content::Bytes(b"c")]);
    let b = Fingerprint::of(&status(None, &[("a", false)]), &[Content::Bytes(b"bc")]);
    assert_ne!(a, b);
}

/// Unknown or oversized content, a truncated list or a length mismatch
/// yields no fingerprint, so nothing is cached for it.
#[test]
fn withheld_when_incomplete() {
    let one = status(None, &[("big.rs", false)]);
    let big = vec![0_u8; MAX_FINGERPRINT_FILE_BYTES + 1];
    assert_eq!(Fingerprint::of(&one, &[Content::Bytes(&big)]), None);
    assert_eq!(Fingerprint::of(&one, &[Content::Unknown]), None);
    assert_eq!(Fingerprint::of(&one, &[]), None);
    let mut truncated = status(None, &[]);
    truncated.truncated = true;
    assert_eq!(Fingerprint::of(&truncated, &[]), None);
}
