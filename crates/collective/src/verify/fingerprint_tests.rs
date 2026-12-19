//! The fingerprint changes with `HEAD`, with every changed file's digest and
//! with deletions, and is withheld whenever the worktree cannot be fully
//! described.

use super::fingerprint::{Content, Fingerprint, is_sha256_hex};
use super::status::{Change, WorktreeStatus};

const DIGEST_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const DIGEST_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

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

/// Same input, same fingerprint; any change to HEAD, a digest or a deletion
/// gives another one.
#[test]
fn follows_head_content_and_deletion() {
    let one = status(Some("a"), &[("src/lib.rs", false)]);
    let base = Fingerprint::of(&one, &[Content::Digest(DIGEST_A)]);
    assert!(base.is_some());
    assert_eq!(base, Fingerprint::of(&one, &[Content::Digest(DIGEST_A)]));
    assert_ne!(base, Fingerprint::of(&one, &[Content::Digest(DIGEST_B)]));
    let other_head = status(Some("b"), &[("src/lib.rs", false)]);
    assert_ne!(
        base,
        Fingerprint::of(&other_head, &[Content::Digest(DIGEST_A)])
    );
    let gone = status(Some("a"), &[("src/lib.rs", true)]);
    assert_ne!(base, Fingerprint::of(&gone, &[Content::Deleted]));
}

/// The case of a digest does not matter; its length and alphabet do.
#[test]
fn digests_are_checked_and_normalized() {
    let one = status(None, &[("a.rs", false)]);
    let upper = DIGEST_A.to_ascii_uppercase();
    assert_eq!(
        Fingerprint::of(&one, &[Content::Digest(DIGEST_A)]),
        Fingerprint::of(&one, &[Content::Digest(&upper)])
    );
    assert!(!is_sha256_hex("abc"));
    assert_eq!(
        Fingerprint::of(&one, &[Content::Digest("not a digest")]),
        None
    );
}

/// Unknown content, a truncated list or a length mismatch yields no
/// fingerprint, so nothing is cached for it.
#[test]
fn withheld_when_incomplete() {
    let one = status(None, &[("dir", false)]);
    assert_eq!(Fingerprint::of(&one, &[Content::Unknown]), None);
    assert_eq!(Fingerprint::of(&one, &[]), None);
    let mut truncated = status(None, &[]);
    truncated.truncated = true;
    assert_eq!(Fingerprint::of(&truncated, &[]), None);
}

/// `sha256sum -z` entries in both modes are read; error text and malformed
/// entries are left out, so those paths stay unknown.
#[test]
fn reads_sha256sum_output() {
    let out = format!("{DIGEST_A}  src/a b.rs\0{DIGEST_B} *bin.dat\0oops\0{DIGEST_A}  \0");
    assert_eq!(
        super::fingerprint::parse_sha256sum(&out),
        [("src/a b.rs", DIGEST_A), ("bin.dat", DIGEST_B)]
    );
}
