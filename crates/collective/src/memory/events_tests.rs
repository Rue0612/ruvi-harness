use super::*;

/// Smallest cap: every append after the first rolls to a new segment.
const ROLL_EVERY_APPEND: u64 = 1;

fn note(id: &str) -> EventKind {
    EventKind::NoteCreated {
        note_id: id.into(),
        evidence: None,
    }
}

/// A log that starts a segment at every append.
fn small(dir: &Path, log: u64, results: u64) -> EventLog {
    let sizes = Sizes {
        segment: ROLL_EVERY_APPEND,
        log,
        results,
    };
    EventLog::open_with(dir, sizes, WriterLock::take(dir).unwrap()).unwrap()
}

fn segments(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<_> = fs::read_dir(dir.join(EVENTS_DIR))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    v.sort();
    v
}

/// Verifies seqs are assigned by the log from 1 and replay returns them
/// unchanged, because callers must never choose sequence numbers.
#[test]
fn append_replay_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let mut log = EventLog::open(tmp.path()).unwrap();
    assert_eq!(log.append(10, note("a")).unwrap(), 1);
    assert_eq!(
        log.append(
            20,
            EventKind::Promoted {
                note_id: "a".into()
            }
        )
        .unwrap(),
        2
    );
    let events = replay(tmp.path()).unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(
        (events[0].seq, events[0].at_ms, events[0].v),
        (1, 10, EVENT_FORMAT_VERSION)
    );
    assert_eq!(
        events[1].kind,
        EventKind::Promoted {
            note_id: "a".into()
        }
    );
}

/// Verifies a reopened log continues numbering, so seqs stay unique across runs.
#[test]
fn reopen_continues_seq() {
    let tmp = tempfile::tempdir().unwrap();
    drop({
        let mut log = EventLog::open(tmp.path()).unwrap();
        log.append(1, note("a")).unwrap();
        log
    });
    let mut log = EventLog::open(tmp.path()).unwrap();
    assert_eq!(log.append(2, note("b")).unwrap(), 2);
}

/// Verifies the single-writer rule: a second open must fail, not interleave.
#[test]
fn second_open_is_locked() {
    let tmp = tempfile::tempdir().unwrap();
    let _first = EventLog::open(tmp.path()).unwrap();
    assert!(matches!(
        EventLog::open(tmp.path()),
        Err(EventLogError::Locked)
    ));
}

/// Verifies a crash-torn last line is ignored by replay, truncated on open and
/// that the next append yields a clean, fully parseable log.
#[test]
fn torn_last_line_is_dropped() {
    let tmp = tempfile::tempdir().unwrap();
    drop({
        let mut log = EventLog::open(tmp.path()).unwrap();
        log.append(1, note("a")).unwrap();
        log
    });
    let seg = segments(tmp.path()).remove(0);
    let mut f = OpenOptions::new().append(true).open(&seg).unwrap();
    f.write_all(br#"{"v":1,"seq":2,"at_ms":2,"kind":"note_cre"#)
        .unwrap();
    assert_eq!(replay(tmp.path()).unwrap().len(), 1);
    let mut log = EventLog::open(tmp.path()).unwrap();
    assert_eq!(log.append(3, note("b")).unwrap(), 2);
    let events = replay(tmp.path()).unwrap();
    assert_eq!(events.iter().map(|e| e.seq).collect::<Vec<_>>(), [1, 2]);
}

/// Verifies a bad line that is not the tail is an error naming file and line,
/// because silently skipping it would hide data loss.
#[test]
fn corrupt_middle_line_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let mut log = EventLog::open(tmp.path()).unwrap();
    log.append(1, note("a")).unwrap();
    log.append(2, note("b")).unwrap();
    let seg = segments(tmp.path()).remove(0);
    let text = fs::read_to_string(&seg).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    lines.insert(1, "garbage");
    fs::write(&seg, lines.join("\n") + "\n").unwrap();
    let err = replay(tmp.path()).unwrap_err();
    assert!(
        matches!(&err, EventLogError::Corrupt { line: 2, .. }),
        "{err}"
    );
}

/// Verifies a newer format version is refused rather than misread.
#[test]
fn newer_version_errors() {
    let tmp = tempfile::tempdir().unwrap();
    drop(EventLog::open(tmp.path()).unwrap());
    let seg = tmp
        .path()
        .join(EVENTS_DIR)
        .join(format!("{:0SEQ_NAME_WIDTH$}.jsonl", 1));
    let newer = EVENT_FORMAT_VERSION + 1;
    fs::write(
        &seg,
        format!(
            "{{\"v\":{newer},\"seq\":1,\"at_ms\":1,\"kind\":\"promoted\",\"note_id\":\"a\"}}\n"
        ),
    )
    .unwrap();
    assert!(matches!(
        replay(tmp.path()),
        Err(EventLogError::Corrupt { line: 1, .. })
    ));
}

/// Verifies rollover names segments by first seq and replay spans them in order.
#[test]
fn segments_roll_over() {
    let tmp = tempfile::tempdir().unwrap();
    let mut log = small(tmp.path(), LOG_SIZE_CAP_BYTES, KEPT_RESULTS_BYTES);
    for i in 0..3 {
        log.append(i, note("a")).unwrap();
    }
    let names: Vec<_> = segments(tmp.path())
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        [
            "00000000000000000001.jsonl",
            "00000000000000000002.jsonl",
            "00000000000000000003.jsonl"
        ]
    );
    assert_eq!(replay(tmp.path()).unwrap().len(), 3);
}

/// Verifies the log is private to the owner (0700 dir, 0600 files).
#[cfg(unix)]
#[test]
fn permissions_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let mut log = EventLog::open(tmp.path()).unwrap();
    log.append(1, note("a")).unwrap();
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&tmp.path().join(EVENTS_DIR)), 0o700);
    assert_eq!(mode(&segments(tmp.path())[0]), 0o600);
    assert_eq!(mode(&tmp.path().join(LOCK_FILE)), 0o600);
}

/// Verifies the exact on-disk JSON shape, which is a wire format.
#[test]
fn json_shape_is_stable() {
    let shapes = [
        (
            EventKind::Observation {
                key: "k".into(),
                pass: true,
                tree: "t".into(),
                failed: vec![],
            },
            r#""kind":"observation","key":"k","pass":true,"tree":"t""#,
        ),
        (
            EventKind::Observation {
                key: "k".into(),
                pass: false,
                tree: "t".into(),
                failed: vec!["f".into()],
            },
            r#""kind":"observation","key":"k","pass":false,"tree":"t","failed":["f"]"#,
        ),
        (
            EventKind::NoteCreated {
                note_id: "n7".into(),
                evidence: Some(Evidence {
                    seq: 6,
                    millibits: 4459,
                }),
            },
            r#""kind":"note_created","note_id":"n7","evidence":{"seq":6,"millibits":4459}"#,
        ),
        (note("n7"), r#""kind":"note_created","note_id":"n7""#),
        (
            EventKind::Tombstone {
                target_seq: 6,
                reason: PurgeReason::Forgotten,
                content_hash: "sha256:0".into(),
            },
            r#""kind":"tombstone","target_seq":6,"reason":"forgotten","content_hash":"sha256:0""#,
        ),
    ];
    for (kind, shape) in shapes {
        let event = Event {
            v: 1,
            seq: 7,
            at_ms: 9,
            kind,
        };
        let line = serde_json::to_string(&event).unwrap();
        assert_eq!(line, format!(r#"{{"v":1,"seq":7,"at_ms":9,{shape}}}"#));
        assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), event);
    }
}

/// Verifies that appending without an end keeps the log near its cap, goes on
/// counting and never loses what happened to a note.
#[test]
fn a_log_that_only_grows_stays_small() {
    const CAP: u64 = 2_000;
    let tmp = tempfile::tempdir().unwrap();
    let mut log = small(tmp.path(), CAP, CAP / 2);
    log.append(0, note("n1")).unwrap();
    for run in 0..300 {
        let kind = EventKind::Observation {
            key: format!("command-{run}"),
            pass: false,
            tree: "t".into(),
            failed: vec![],
        };
        assert_eq!(log.append(0, kind).unwrap(), run + 2);
        let size = trim::size(&tmp.path().join(EVENTS_DIR)).unwrap();
        assert!(size < CAP + 200, "{size}");
    }
    drop(log);
    assert_eq!(EventLog::open(tmp.path()).unwrap().next_seq(), 302);
    let events = replay(tmp.path()).unwrap();
    assert_eq!(events[0].kind, note("n1"));
    assert_eq!(events.last().unwrap().seq, 301);
}

#[test]
fn append_batch_assigns_sequential_seqs_and_rolls_segments() {
    let tmp = tempfile::tempdir().unwrap();
    let mut log = EventLog::open(tmp.path()).unwrap();
    assert_eq!(log.append_batch(10, []).unwrap(), [] as [u64; 0]);
    assert_eq!(log.next_seq(), 1);
    let kinds = vec![
        note("a"),
        EventKind::Served {
            note_id: "a".into(),
            task_id: "t-1".into(),
        },
        EventKind::Promoted {
            note_id: "a".into(),
        },
    ];
    let seqs = log.append_batch(20, kinds.clone()).unwrap();
    assert_eq!(seqs, [1, 2, 3]);
    let events = replay(tmp.path()).unwrap();
    assert_eq!(events.len(), 3);
    assert_eq!(
        events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(
        events.into_iter().map(|e| e.kind).collect::<Vec<_>>(),
        kinds
    );

    let rolled = tempfile::tempdir().unwrap();
    let mut small_log = small(rolled.path(), LOG_SIZE_CAP_BYTES, KEPT_RESULTS_BYTES);
    let rolled_seqs = small_log
        .append_batch(30, [note("a"), note("b"), note("c")])
        .unwrap();
    assert_eq!(rolled_seqs, [1, 2, 3]);
    let names: Vec<_> = segments(rolled.path())
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        [
            "00000000000000000001.jsonl",
            "00000000000000000002.jsonl",
            "00000000000000000003.jsonl",
        ]
    );
    assert_eq!(replay(rolled.path()).unwrap().len(), 3);
}
