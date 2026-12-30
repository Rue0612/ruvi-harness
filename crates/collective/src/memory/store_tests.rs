use super::*;
use crate::memory::events::EVENTS_DIR;
use crate::memory::format::FORMAT_FILE;
use crate::memory::note::MAX_BODY_BYTES;

const SECRET_WORD: &str = "xylophone";

fn from(session: &str) -> NewNote {
    NewNote {
        title: "The limit counts in day_spend.rs".to_owned(),
        body: format!("Not in limits.rs. {SECRET_WORD}\n"),
        task: Some("task-1".to_owned()),
        provenance: Provenance::Agent {
            agent_id: "agent-1".to_owned(),
            session_id: session.to_owned(),
        },
        anchors: vec![Anchor::Repo {}],
        evidence: None,
    }
}

fn about(seq: u64) -> Evidence {
    Evidence {
        seq,
        millibits: 4459,
    }
}

fn open(dir: &Path) -> Memory {
    let memory = Memory::open(dir).unwrap();
    assert_eq!(memory.problems(), []);
    memory
}

fn note_file(dir: &Path, id: &str) -> PathBuf {
    dir.join(NOTES_DIR).join(format!("{id}.md"))
}

/// Every byte of every file under `dir`.
fn all_bytes(dir: &Path) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(all_bytes(&path));
        } else {
            out.extend(fs::read(path).unwrap());
        }
    }
    out
}

fn holds(dir: &Path, word: &str) -> bool {
    all_bytes(dir)
        .windows(word.len())
        .any(|bytes| bytes == word.as_bytes())
}

#[test]
fn everything_is_the_same_after_opening_again() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("memory");
    let mut memory = open(&dir);
    let seen = memory
        .observe(
            1,
            Observed {
                key: "cargo test".into(),
                pass: false,
                tree: "tree".into(),
                failed: vec!["one".into()],
            },
        )
        .unwrap();
    let new = NewNote {
        evidence: Some(about(seen)),
        ..from("s1")
    };
    let kept = memory.add(2, new).unwrap();
    let held = memory.add(3, from("s2")).unwrap();
    memory.confirm(4, &kept).unwrap();
    memory.promote(5, &kept).unwrap();
    memory.quarantine(6, "s2").unwrap();
    // Also what that session writes afterwards.
    let later = memory.add(7, from("s2")).unwrap();

    let before: Vec<_> = memory.notes().cloned().collect();
    drop(memory);
    let memory = open(&dir);
    assert_eq!(memory.notes().cloned().collect::<Vec<_>>(), before);

    let kept = memory.note(&kept).unwrap();
    assert_eq!(kept.evidence, Some(about(seen)));
    assert_eq!(kept.created_at_ms, 2);
    assert!(kept.status.promoted && kept.status.user_confirmed && !kept.status.quarantined);
    for id in [held, later] {
        assert!(memory.note(&id).unwrap().status.quarantined, "{id}");
    }
}

#[test]
fn a_purged_note_is_in_no_byte_on_the_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = open(tmp.path());
    let id = memory.add(1, from("s1")).unwrap();
    assert!(holds(tmp.path(), SECRET_WORD));
    memory.purge(2, &id, PurgeReason::Forgotten).unwrap();
    assert!(!holds(tmp.path(), SECRET_WORD));
    assert!(!holds(tmp.path(), "day_spend"));
    assert!(memory.note(&id).is_none());
    assert!(matches!(
        memory.purge(3, &id, PurgeReason::Forgotten),
        Err(MemoryError::Unknown(_))
    ));
    drop(memory);
    let mut memory = open(tmp.path());
    assert_eq!(memory.notes().count(), 0);
    assert_ne!(memory.add(4, from("s1")).unwrap(), id);
}

#[test]
fn a_purge_that_a_crash_cut_short_is_finished() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = open(tmp.path());
    let id = memory.add(1, from("s1")).unwrap();
    let file = note_file(tmp.path(), &id);
    let text = fs::read(&file).unwrap();
    memory.purge(2, &id, PurgeReason::Canary).unwrap();
    drop(memory);
    fs::write(&file, text).unwrap();

    assert_eq!(open(tmp.path()).notes().count(), 0);
    assert!(!file.exists());
}

#[test]
fn what_does_not_fit_the_log_is_reported_and_left_out() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = open(tmp.path());
    let gone = memory.add(1, from("s1")).unwrap();
    let swapped = memory.add(2, from("s1")).unwrap();
    let grown = memory.add(3, from("s1")).unwrap();
    let good = memory.add(4, from("s1")).unwrap();
    drop(memory);
    let file = |id: &str| note_file(tmp.path(), id);
    fs::remove_file(file(&gone)).unwrap();
    fs::copy(file(&good), file(&swapped)).unwrap();
    let text = fs::read_to_string(file(&grown)).unwrap();
    fs::write(file(&grown), text + &"x".repeat(MAX_BODY_BYTES)).unwrap();
    // What an agent that got out of its sandbox could drop here.
    fs::copy(file(&good), file("n99")).unwrap();

    let memory = Memory::open(tmp.path()).unwrap();
    let ids: Vec<_> = memory.notes().map(|n| n.frontmatter.id.clone()).collect();
    assert_eq!(ids, [good]);
    let bad: Vec<_> = memory
        .problems()
        .iter()
        .filter_map(|problem| match problem {
            Problem::BadFile { note_id, .. } => Some(note_id.clone()),
            Problem::NotInLog(_) => None,
        })
        .collect();
    assert_eq!(bad, [gone, swapped, grown]);
    assert!(memory.problems().contains(&Problem::NotInLog(file("n99"))));
}

#[test]
fn a_refused_note_leaves_no_trace() {
    let tmp = tempfile::tempdir().unwrap();
    let mut memory = open(tmp.path());
    let wrong = NewNote {
        title: "two\nlines".into(),
        ..from("s1")
    };
    assert!(matches!(memory.add(1, wrong), Err(MemoryError::Note(_))));
    let unseen = NewNote {
        evidence: Some(about(9)),
        ..from("s1")
    };
    assert!(matches!(
        memory.add(1, unseen),
        Err(MemoryError::UnknownEvidence(9))
    ));
    drop(memory);
    assert_eq!(open(tmp.path()).notes().count(), 0);
    assert!(!holds(tmp.path(), SECRET_WORD));
}

#[test]
fn only_one_can_be_open() {
    let tmp = tempfile::tempdir().unwrap();
    let first = open(tmp.path());
    assert!(matches!(
        Memory::open(tmp.path()),
        Err(MemoryError::Log(EventLogError::Locked))
    ));
    drop(first);
    open(tmp.path());
}

#[test]
fn a_newer_version_is_refused_and_left_as_it_is() {
    let tmp = tempfile::tempdir().unwrap();
    let newer = r#"{"format":"collective-memory","version":99}"#;
    fs::write(tmp.path().join(FORMAT_FILE), newer).unwrap();
    assert!(matches!(
        Memory::open(tmp.path()),
        Err(MemoryError::Format(FormatError::TooNew { .. }))
    ));
    assert_eq!(
        fs::read_to_string(tmp.path().join(FORMAT_FILE)).unwrap(),
        newer
    );
    assert!(!tmp.path().join(EVENTS_DIR).exists());
}
