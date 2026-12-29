use super::*;
use crate::memory::anchor::TaggedHash;

fn sample(id: &str) -> NoteFrontmatter {
    NoteFrontmatter {
        id: id.to_owned(),
        created_seq: 7,
        title: "The limit counts in day_spend.rs".to_owned(),
        task: Some("task-1".to_owned()),
        provenance: Provenance::Agent {
            agent_id: "agent-1".to_owned(),
            session_id: "session-1".to_owned(),
        },
        anchors: vec![
            Anchor::File {
                path: "src/day_spend.rs".to_owned(),
                blob: TaggedHash::parse(&format!("sha1:{}", "a".repeat(40))).unwrap(),
            },
            Anchor::Repo {},
        ],
    }
}

#[test]
fn a_note_that_says_too_much_or_nothing_is_not_written() {
    let dir = tempfile::tempdir().unwrap();
    let title = |title: &str| NoteFrontmatter {
        title: title.to_owned(),
        ..sample("n-1")
    };
    for wrong in ["", "  ", "two\nlines", "bell\u{7}"] {
        let err = write_note(dir.path(), &title(wrong), "x").unwrap_err();
        assert!(matches!(err, NoteError::InvalidTitle), "{wrong:?}");
    }
    let long = title(&"é".repeat(MAX_TITLE_CHARS + 1));
    assert!(matches!(
        write_note(dir.path(), &long, "x"),
        Err(NoteError::InvalidTitle)
    ));
    assert!(matches!(
        write_note(dir.path(), &sample("n-1"), &"x".repeat(MAX_BODY_BYTES + 1)),
        Err(NoteError::BodyTooLong)
    ));
    let anchors = |anchors| NoteFrontmatter {
        anchors,
        ..sample("n-1")
    };
    for count in [0, MAX_ANCHORS + 1] {
        let err = write_note(dir.path(), &anchors(vec![Anchor::Repo {}; count]), "x").unwrap_err();
        assert!(matches!(err, NoteError::AnchorCount), "{count}");
    }
    let outside = Anchor::File {
        path: "../x".to_owned(),
        blob: TaggedHash::parse(&format!("sha1:{}", "a".repeat(40))).unwrap(),
    };
    assert!(matches!(
        write_note(dir.path(), &anchors(vec![outside]), "x"),
        Err(NoteError::Anchor(_))
    ));
    assert!(!dir.path().join(NOTES_DIR).exists());
    let longest = title(&"é".repeat(MAX_TITLE_CHARS));
    write_note(dir.path(), &longest, &"x".repeat(MAX_BODY_BYTES)).unwrap();
}

#[test]
fn write_then_read_round_trips() {
    // Verifies the file format is lossless, since the file is the only copy of the text.
    let dir = tempfile::tempdir().unwrap();
    let fm = sample("n-1");
    let body = "Line one\n+++\nline three\n";
    write_note(dir.path(), &fm, body).unwrap();
    let (read_fm, read_body) = read_note(dir.path(), "n-1").unwrap();
    assert_eq!(read_fm, fm);
    assert_eq!(read_body, body);
}

#[test]
fn writing_the_same_id_twice_fails_and_keeps_first_content() {
    // Verifies immutability: a second write must never overwrite the first note.
    let dir = tempfile::tempdir().unwrap();
    write_note(dir.path(), &sample("n-1"), "first").unwrap();
    let err = write_note(dir.path(), &sample("n-1"), "second").unwrap_err();
    assert!(matches!(err, NoteError::AlreadyExists(id) if id == "n-1"));
    assert_eq!(read_note(dir.path(), "n-1").unwrap().1, "first");
}

#[test]
fn invalid_ids_are_rejected_before_touching_disk() {
    // Verifies path traversal and unsafe names never reach the filesystem.
    let dir = tempfile::tempdir().unwrap();
    for id in ["../x", "", "Upper", "a/b"] {
        let err = write_note(dir.path(), &sample(id), "x").unwrap_err();
        assert!(matches!(err, NoteError::InvalidId(_)), "{id:?}");
        assert!(matches!(
            read_note(dir.path(), id),
            Err(NoteError::InvalidId(_))
        ));
        assert!(matches!(
            purge_note(dir.path(), id),
            Err(NoteError::InvalidId(_))
        ));
    }
    assert!(!dir.path().join(NOTES_DIR).exists());
}

#[test]
fn malformed_files_are_errors() {
    // Verifies a damaged or hand-edited file fails loudly instead of yielding wrong data.
    let dir = tempfile::tempdir().unwrap();
    let notes = dir.path().join(NOTES_DIR);
    fs::create_dir_all(&notes).unwrap();
    let cases = [
        ("no-open", "id = \"no-open\"\n"),
        (
            "no-close",
            "+++\nid = \"no-close\"\ncreated_seq = 1\ntitle = \"t\"\nanchors = []\nprovenance = { source = \"user\" }\n",
        ),
        (
            "unknown",
            "+++\nid = \"unknown\"\ncreated_seq = 1\ntitle = \"t\"\nanchors = []\nprovenance = { source = \"user\" }\nextra = 1\n+++\nb",
        ),
    ];
    for (id, text) in cases {
        fs::write(notes.join(format!("{id}.md")), text).unwrap();
        assert!(read_note(dir.path(), id).is_err(), "{id}");
    }
    assert!(matches!(
        read_note(dir.path(), "no-open"),
        Err(NoteError::Malformed(_))
    ));
    assert!(matches!(
        read_note(dir.path(), "unknown"),
        Err(NoteError::Parse(_))
    ));
}

#[test]
fn purge_removes_the_file_and_second_purge_is_not_found() {
    // Verifies purge deletes the only copy and reports a missing note distinctly.
    let dir = tempfile::tempdir().unwrap();
    let path = write_note(dir.path(), &sample("n-1"), "x").unwrap();
    purge_note(dir.path(), "n-1").unwrap();
    assert!(!path.exists());
    assert!(matches!(
        purge_note(dir.path(), "n-1"),
        Err(NoteError::NotFound(id)) if id == "n-1"
    ));
    assert!(matches!(
        read_note(dir.path(), "n-1"),
        Err(NoteError::NotFound(_))
    ));
}

#[cfg(unix)]
#[test]
fn notes_are_private_to_the_owner() {
    // Verifies notes may hold sensitive text, so dir is 0700 and file is 0600.
    use std::os::unix::fs::PermissionsExt;

    use crate::private_fs::{PRIVATE_DIR_MODE, PRIVATE_FILE_MODE};
    let dir = tempfile::tempdir().unwrap();
    let path = write_note(dir.path(), &sample("n-1"), "x").unwrap();
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(path.parent().unwrap()), PRIVATE_DIR_MODE);
    assert_eq!(mode(&path), PRIVATE_FILE_MODE);
}

#[test]
fn file_text_is_exact() {
    // Verifies the on-disk layout (`+++`, TOML, `+++`, body) that other tools rely on.
    let dir = tempfile::tempdir().unwrap();
    let path = write_note(dir.path(), &sample("n-1"), "Body\n").unwrap();
    let hash = "a".repeat(40);
    let expected = format!(
        r#"+++
id = "n-1"
created_seq = 7
title = "The limit counts in day_spend.rs"
task = "task-1"

[provenance]
source = "agent"
agent_id = "agent-1"
session_id = "session-1"

[[anchors]]
kind = "file"
path = "src/day_spend.rs"
blob = "sha1:{hash}"

[[anchors]]
kind = "repo"
+++
Body
"#
    );
    assert_eq!(fs::read_to_string(path).unwrap(), expected);
}
