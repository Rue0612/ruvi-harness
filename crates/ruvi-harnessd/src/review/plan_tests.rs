use std::collections::HashMap;

use super::*;
use crate::git_reader::{BlobRead, GitReadError, ObjectId, Skipped, TreeChange, TreeDiff};

/// Blobs by id, in memory.
#[derive(Default)]
struct Blobs(HashMap<ObjectId, BlobRead>);

impl Blobs {
    fn add(&mut self, n: u8, read: BlobRead) -> ObjectId {
        let id = oid(n);
        self.0.insert(id, read);
        id
    }

    fn text(&mut self, n: u8, text: &str) -> ObjectId {
        self.add(n, BlobRead::Bytes(text.as_bytes().to_vec()))
    }
}

impl BlobSource for Blobs {
    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        self.0.get(&blob).cloned().ok_or(GitReadError::NotFound {
            id: blob,
            expected: "blob",
        })
    }
}

fn oid(n: u8) -> ObjectId {
    ObjectId::parse(&format!("{n:040x}")).expect("valid id")
}

fn change(path: &str, old: Option<ObjectId>, new: Option<ObjectId>) -> TreeChange {
    TreeChange {
        path: path.to_owned(),
        old,
        new,
        replaced: false,
    }
}

fn diff(changes: Vec<TreeChange>) -> TreeDiff {
    TreeDiff {
        changes,
        skipped: Skipped::default(),
    }
}

#[test]
fn writes_creates_and_deletes() {
    let mut blobs = Blobs::default();
    let a0 = blobs.text(1, "old\n");
    let a1 = blobs.text(2, "new\n");
    let b1 = blobs.text(3, "created\n");
    let c0 = blobs.text(4, "gone\n");
    let plan = build_plan(
        &mut blobs,
        diff(vec![
            change("a.rs", Some(a0), Some(a1)),
            change("b.rs", None, Some(b1)),
            change("c.rs", Some(c0), None),
        ]),
    )
    .expect("plan");
    assert_eq!(
        plan.changes,
        vec![
            FileChange::Write {
                path: "a.rs".into(),
                base: Some(a0),
                base_sha256: Some(text_sha256("old\n")),
                text: "new\n".into()
            },
            FileChange::Write {
                path: "b.rs".into(),
                base: None,
                base_sha256: None,
                text: "created\n".into()
            },
            FileChange::Delete {
                path: "c.rs".into(),
                base: c0,
                base_sha256: text_sha256("gone\n"),
            },
        ]
    );
    assert_eq!(plan.left_out, vec![]);
}

#[test]
fn text_sha256_is_lowercase_hex() {
    // `printf '' | sha256sum`
    assert_eq!(
        text_sha256(""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

#[test]
fn binary_non_utf8_and_large_files_are_left_out() {
    let mut blobs = Blobs::default();
    let text = blobs.text(1, "text\n");
    let nul = blobs.add(2, BlobRead::Bytes(b"a\0b".to_vec()));
    let latin1 = blobs.add(3, BlobRead::Bytes(vec![0xe9]));
    let big = blobs.add(4, BlobRead::TooLarge { size: u64::MAX });
    let plan = build_plan(
        &mut blobs,
        diff(vec![
            change("nul.bin", Some(text), Some(nul)),
            change("latin1.txt", None, Some(latin1)),
            change("big.rs", Some(big), Some(text)),
            change("gone.bin", Some(nul), None),
        ]),
    )
    .expect("plan");
    let reasons: Vec<(&str, LeftOutReason)> = plan
        .left_out
        .iter()
        .map(|l| (l.path.as_str(), l.reason))
        .collect();
    assert_eq!(
        reasons,
        vec![
            ("nul.bin", LeftOutReason::Binary),
            ("latin1.txt", LeftOutReason::Binary),
            ("big.rs", LeftOutReason::TooLarge),
            ("gone.bin", LeftOutReason::Binary),
        ]
    );
    assert_eq!(plan.changes, vec![]);
}

#[test]
fn a_nul_past_the_probe_is_text() {
    let mut blobs = Blobs::default();
    let mut bytes = vec![b'a'; BINARY_PROBE_BYTES];
    bytes.push(0);
    let late = blobs.add(1, BlobRead::Bytes(bytes));
    let plan =
        build_plan(&mut blobs, diff(vec![change("late.txt", None, Some(late))])).expect("plan");
    assert_eq!(plan.changes.len(), 1);
}

#[test]
fn files_past_the_cap_are_left_out() {
    let mut blobs = Blobs::default();
    let small = blobs.text(1, "x\n");
    let changes = (0..=MAX_REVIEW_FILES)
        .map(|i| change(&format!("f{i}.rs"), None, Some(small)))
        .collect();
    let plan = build_plan(&mut blobs, diff(changes)).expect("plan");
    assert_eq!(plan.changes.len(), MAX_REVIEW_FILES);
    assert_eq!(
        plan.left_out,
        vec![LeftOut {
            path: format!("f{MAX_REVIEW_FILES}.rs"),
            reason: LeftOutReason::ReviewFull
        }]
    );
}

#[test]
fn bytes_past_the_cap_are_left_out() {
    let mut blobs = Blobs::default();
    let half = blobs.add(1, BlobRead::Bytes(vec![b'a'; MAX_REVIEW_BYTES / 2 + 1]));
    let plan = build_plan(
        &mut blobs,
        diff(vec![
            change("a.txt", None, Some(half)),
            change("b.txt", None, Some(half)),
        ]),
    )
    .expect("plan");
    assert_eq!(plan.changes.len(), 1);
    assert_eq!(plan.left_out[0].reason, LeftOutReason::ReviewFull);
}

#[test]
fn json_carries_bases_texts_and_reasons() {
    let mut blobs = Blobs::default();
    let a0 = blobs.text(1, "old\n");
    let a1 = blobs.text(2, "new\n");
    let nul = blobs.add(3, BlobRead::Bytes(vec![0]));
    let plan = build_plan(
        &mut blobs,
        diff(vec![
            change("a.rs", Some(a0), Some(a1)),
            change("d.rs", Some(a0), None),
            change("x.bin", None, Some(nul)),
        ]),
    )
    .expect("plan");
    let json = plan.to_json();
    assert_eq!(json["changes"][0]["base"], a0.as_str());
    assert_eq!(json["changes"][0]["text"], "new\n");
    assert_eq!(json["changes"][1]["delete"], true);
    assert_eq!(json["leftOut"][0]["reason"], "binary");
    assert_eq!(json["skipped"]["symlinks"], 0);
    assert!(!plan.is_empty());
}

#[test]
fn an_unreadable_blob_is_an_error() {
    let mut blobs = Blobs::default();
    assert!(build_plan(&mut blobs, diff(vec![change("a.rs", None, Some(oid(9)))])).is_err());
}

#[test]
fn lines_with_new_invisible_characters_are_noted_even_when_left_out() {
    let mut blobs = Blobs::default();
    let old = blobs.text(1, "fa\u{200c}rsi\n");
    let new = blobs.text(2, "fa\u{200c}rsi\na\u{202e}b\n");
    let more = blobs.text(4, "fa\u{200c}rsi\nb\n");
    let huge = blobs.text(3, &format!("\u{200b}{}", "x".repeat(MAX_REVIEW_BYTES)));
    let plan = build_plan(
        &mut blobs,
        diff(vec![
            change("a.rs", Some(old), Some(new)),
            change("known.rs", Some(old), Some(more)),
            change("huge.txt", None, Some(huge)),
        ]),
    )
    .expect("plan");
    assert_eq!(plan.hidden.keys().collect::<Vec<_>>(), ["a.rs", "huge.txt"]);
    assert_eq!(plan.hidden["a.rs"][0].line, 2);
    assert_eq!(plan.left_out[0].path, "huge.txt");
}

#[test]
fn a_new_text_that_names_its_interpreter_is_a_script() {
    let mut blobs = Blobs::default();
    let script = blobs.text(1, "#!/bin/sh\nls\n");
    let rust = blobs.text(2, "#![forbid(unsafe_code)]\n");
    let plan = build_plan(
        &mut blobs,
        diff(vec![
            change("release", None, Some(script)),
            change("lib.rs", None, Some(rust)),
            change("gone", Some(script), None),
        ]),
    )
    .expect("plan");
    assert_eq!(plan.scripts.iter().collect::<Vec<_>>(), ["release"]);
}

/// A file that became a link has no new text either, but it was not deleted.
#[test]
fn a_file_that_became_a_link_is_no_deletion() {
    let mut blobs = Blobs::default();
    let old = blobs.text(1, "old\n");
    let mut gone = change("a.rs", Some(old), None);
    gone.replaced = true;
    let plan = build_plan(&mut blobs, diff(vec![gone])).unwrap();
    assert_eq!(plan.changes, []);
    assert_eq!(plan.left_out[0].reason, LeftOutReason::Replaced);
}

/// Its text has nothing to accept, and a review can't change permissions.
#[test]
fn a_file_with_only_other_permissions_is_told_of_and_not_proposed() {
    let mut blobs = Blobs::default();
    let script = blobs.text(1, "echo\n");
    let changes = vec![change("run.sh", Some(script), Some(script))];
    let plan = build_plan(&mut blobs, diff(changes)).expect("plan");
    assert_eq!(plan.changes, vec![]);
    assert_eq!(plan.left_out[0].reason, LeftOutReason::Permissions);
}
