//! Which deletions of an agent get into the review.

use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};

use super::*;

const OLD: &str = "fn a() {}\n";

fn deletion(path: &str) -> Change {
    Change {
        path: path.to_owned(),
        base_sha256: Some(text_sha256(OLD)),
        text: None,
        delete: true,
    }
}

fn project(files: &[&str]) -> TempDir {
    let dir = tempdir().unwrap();
    for file in files {
        std::fs::write(dir.path().join(file), OLD).unwrap();
    }
    dir
}

/// Why each file of `review` stays with the user.
fn held(review: &Review) -> Vec<&str> {
    review.held.iter().map(|(_, why)| why.as_str()).collect()
}

fn open(dir: &TempDir, file: &str, modified: bool) -> OpenBuffer {
    OpenBuffer {
        buffer: 4,
        path: dir.path().join(file),
        modified,
    }
}

/// The user's file is still what the agent deleted, also while it is open.
#[test]
fn a_deleted_file_is_proposed() {
    let dir = project(&["a.rs"]);
    for buffers in [vec![], vec![open(&dir, "a.rs", false)]] {
        let mut review = Review::default();
        review.add_deletion(dir.path(), &buffers, deletion("a.rs"));
        let path = dir.path().canonicalize().unwrap().join("a.rs");
        let wanted = json!({ "path": path, "delete": true });
        assert_eq!(review.proposed, [wanted]);
        assert!(review.proposed_paths.contains("a.rs"));
        assert_eq!(review.befores[0].text.as_deref(), Some(OLD));
        assert_eq!(held(&review), [""; 0]);
    }
}

/// The user's own work on the file is never proposed for deletion.
#[test]
fn a_file_the_user_changed_is_held() {
    let dir = project(&["a.rs", "b.rs"]);
    std::fs::write(dir.path().join("a.rs"), "mine\n").unwrap();
    std::fs::write(dir.path().join("c.rs"), [0xff, 0xfe]).unwrap();
    let buffers = [open(&dir, "b.rs", true)];
    let mut review = Review::default();
    for path in ["a.rs", "b.rs", "c.rs"] {
        review.add_deletion(dir.path(), &buffers, deletion(path));
    }
    assert_eq!(held(&review), [CHANGED, UNSAVED, UNREADABLE]);
    assert_eq!(review.proposed, [Value::Null; 0]);
}

#[cfg(unix)]
#[test]
fn a_file_behind_a_link_is_held() {
    use std::os::unix::fs::symlink;

    let (dir, outside) = (project(&["real.rs"]), project(&["a.rs"]));
    symlink(outside.path(), dir.path().join("out")).unwrap();
    symlink("real.rs", dir.path().join("a.rs")).unwrap();
    let mut review = Review::default();
    for path in ["out/a.rs", "a.rs"] {
        review.add_deletion(dir.path(), &[], deletion(path));
    }
    assert_eq!(held(&review), [LINKED, LINKED]);
    assert_eq!(review.proposed, [Value::Null; 0]);
}

/// There is nothing to delete, and nothing to merge.
#[test]
fn a_file_the_user_deleted_too_is_only_said_on_the_map() {
    let dir = project(&[]);
    let mut review = Review::default();
    review.add_deletion(dir.path(), &[], deletion("a.rs"));
    assert_eq!(review.gone, [("a.rs".to_owned(), ALREADY.to_owned())]);
    assert_eq!(held(&review), [""; 0]);
    assert_eq!(review.proposed, [Value::Null; 0]);
}

/// What the chat's pull request has counts, and not what is in the folder.
#[test]
fn a_file_of_the_pull_request_is_deleted_there() {
    let dir = project(&[]);
    let mut review = Review::default();
    review.add_deletion_on_pull(dir.path(), deletion("a.rs"), Some(OLD));
    let path = dir.path().join("a.rs");
    let wanted = json!({ "path": path, "delete": true, "base": { "text": OLD } });
    assert_eq!(review.proposed, [wanted]);
    assert!(review.deletions.contains("a.rs"));

    let mut review = Review::default();
    review.add_deletion_on_pull(dir.path(), deletion("a.rs"), Some("other\n"));
    assert_eq!(held(&review), [CHANGED]);
    review.add_deletion_on_pull(dir.path(), deletion("b.rs"), None);
    assert_eq!(review.gone, [("b.rs".to_owned(), ALREADY.to_owned())]);
    assert_eq!(review.proposed, [] as [Value; 0]);
}

/// A review can't carry it, so it is not read whole either.
#[test]
fn a_file_too_large_for_a_review_is_held() {
    let dir = project(&["a.rs"]);
    let text = " ".repeat(MAX_REVIEW_BYTES + 1);
    std::fs::write(dir.path().join("a.rs"), &text).unwrap();
    let mut review = Review::default();
    let base_sha256 = Some(text_sha256(&text));
    let change = Change {
        base_sha256,
        ..deletion("a.rs")
    };
    review.add_deletion(dir.path(), &[], change);
    assert_eq!(held(&review), [UNREADABLE]);
    assert_eq!(review.proposed, [Value::Null; 0]);
}
