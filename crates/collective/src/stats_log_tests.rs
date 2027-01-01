use std::fs;

use super::*;

const TASK: &str = "task-1";

fn turn(agent: &str, n: u64, source: TokenSource) -> StatsRecord {
    StatsRecord::Turn {
        agent: agent.into(),
        turn: n,
        input: 100,
        cache_read: 1_000,
        cache_write: 10,
        output: 50,
        source,
    }
}

fn wasted(tool: &str, bytes: u64) -> StatsRecord {
    StatsRecord::Wasted {
        agent: "a1".into(),
        turn: 1,
        tool: tool.into(),
        reason: WastedReason::Denied,
        bytes,
        args_sha256: None,
        result_sha256: None,
    }
}

fn log_text(dir: &Path) -> String {
    fs::read_to_string(stats_path(dir, TASK).unwrap()).unwrap()
}

/// Every kind of record survives a write and a replay, and the replay folds
/// them into the task totals: unknown-source turns add no tokens, wasted
/// calls cost the bytes-based estimate, injected bytes are summed.
#[test]
fn replay_rebuilds_the_task_totals() {
    let tmp = tempfile::tempdir().unwrap();
    let mut log = StatsLog::open(tmp.path(), TASK).unwrap();
    log.append(StatsRecord::Start { at_ms: 7 }).unwrap();
    log.append(turn("a1", 1, TokenSource::Driver)).unwrap();
    log.append(turn("a1", 2, TokenSource::Unknown)).unwrap();
    log.append(StatsRecord::Injected {
        agent: "a1".into(),
        turn: 1,
        bytes: 300,
        what: InjectedKind::PushBlock,
    })
    .unwrap();
    log.append(wasted("shell_cargo", 9)).unwrap();
    drop(log);

    let replayed = replay(tmp.path(), TASK).unwrap();
    assert_eq!(replayed.stats.input(), 100);
    assert_eq!(replayed.stats.cache_read(), 1_000);
    assert_eq!(replayed.stats.unknown_turns(), 1);
    assert_eq!(replayed.stats.wasted_calls(), 1);
    assert_eq!(replayed.stats.wasted_tokens(), estimate_tokens(9));
    assert_eq!(replayed.injected_bytes, 300);
    assert_eq!((replayed.stats.turns(), replayed.output_reads), (2, 0));
    assert_eq!(replayed.stats.wasted_by(WastedReason::Denied), 1);
    assert_eq!(replayed.stats.wasted_by(WastedReason::Repeated), 0);
    assert!(!replayed.truncated);
}

/// The on-disk lines are the format the design documents: `v` first on every
/// line, then the `t` tag and the fields. Other tools (`jq`, the benchmark)
/// read these bytes, so a serde change that alters them must fail here.
#[test]
fn lines_match_the_documented_format() {
    let tmp = tempfile::tempdir().unwrap();
    let mut log = StatsLog::open(tmp.path(), TASK).unwrap();
    log.append(turn("a1", 3, TokenSource::Proxy)).unwrap();
    log.append(wasted("output_read", 12)).unwrap();
    log.append(StatsRecord::Injected {
        agent: "a1".into(),
        turn: 3,
        bytes: 5,
        what: InjectedKind::OutputRead,
    })
    .unwrap();
    assert_eq!(
        log_text(tmp.path()),
        concat!(
            r#"{"v":1,"t":"turn","agent":"a1","turn":3,"input":100,"cache_read":1000,"cache_write":10,"output":50,"source":"proxy"}"#,
            "\n",
            r#"{"v":1,"t":"wasted","agent":"a1","turn":1,"tool":"output_read","reason":"denied","bytes":12}"#,
            "\n",
            r#"{"v":1,"t":"injected","agent":"a1","turn":3,"bytes":5,"what":"output_read"}"#,
            "\n",
        )
    );
}

/// Names come from agents, so control characters (which could forge lines in
/// a terminal) are stripped and long names are cut to the named maximum.
#[test]
fn names_are_sanitized_before_writing() {
    let tmp = tempfile::tempdir().unwrap();
    let mut log = StatsLog::open(tmp.path(), TASK).unwrap();
    let padding = "x".repeat(MAX_NAME_CHARS + 10);
    log.append(wasted(&format!("bad\u{1b}[31m\nname{padding}"), 1))
        .unwrap();
    let text = log_text(tmp.path());
    let expected: String = format!("bad[31mname{padding}")
        .chars()
        .take(MAX_NAME_CHARS)
        .collect();
    assert!(text.contains(&format!(r#""tool":"{expected}""#)), "{text}");
    assert_eq!(text.lines().count(), 1);
}

/// Past the cap the log writes one `truncated` line and drops everything
/// after it, also after reopening, so a runaway agent cannot fill the disk
/// and the file never grows past the cap.
#[test]
fn the_size_cap_stops_the_log_with_one_marker() {
    let tmp = tempfile::tempdir().unwrap();
    let cap = 300;
    let mut log = StatsLog::open_with_cap(tmp.path(), TASK, cap).unwrap();
    let mut outcomes = Vec::new();
    for n in 0..10 {
        outcomes.push(log.append(turn("a1", n, TokenSource::Driver)).unwrap());
    }
    assert_eq!(outcomes[0], Appended::Written);
    let marker = outcomes.iter().position(|o| *o == Appended::Truncated);
    let marker = marker.expect("the cap was reached");
    assert!(
        outcomes[marker + 1..]
            .iter()
            .all(|o| *o == Appended::Dropped)
    );
    drop(log);

    let mut reopened = StatsLog::open_with_cap(tmp.path(), TASK, cap).unwrap();
    let after = reopened.append(turn("a1", 99, TokenSource::Driver));
    assert_eq!(after.unwrap(), Appended::Dropped);
    let text = log_text(tmp.path());
    assert!(text.len() as u64 <= cap);
    assert!(text.ends_with("{\"v\":1,\"t\":\"truncated\"}\n"));
    assert!(replay(tmp.path(), TASK).unwrap().truncated);
}

/// A log written by a newer daemon is never written or misread by this one:
/// both the writer and the reader report the version.
#[test]
fn a_newer_version_is_read_only() {
    let tmp = tempfile::tempdir().unwrap();
    let path = stats_path(tmp.path(), TASK).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "{\"v\":2,\"t\":\"future\",\"x\":1}\n").unwrap();
    assert!(matches!(
        StatsLog::open(tmp.path(), TASK),
        Err(StatsLogError::NewerVersion { found: 2 })
    ));
    assert!(matches!(
        replay(tmp.path(), TASK),
        Err(StatsLogError::NewerVersion { found: 2 })
    ));
    assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 1);
}

/// A crash mid-append leaves a torn last line: readers ignore it, and the
/// next writer cuts it off so the next record starts on its own line.
#[test]
fn a_torn_tail_is_dropped() {
    let tmp = tempfile::tempdir().unwrap();
    let mut log = StatsLog::open(tmp.path(), TASK).unwrap();
    log.append(turn("a1", 1, TokenSource::Driver)).unwrap();
    drop(log);
    let path = stats_path(tmp.path(), TASK).unwrap();
    let mut text = fs::read_to_string(&path).unwrap();
    text.push_str(r#"{"v":1,"t":"tu"#);
    fs::write(&path, &text).unwrap();
    assert_eq!(replay(tmp.path(), TASK).unwrap().stats.input(), 100);

    let mut log = StatsLog::open(tmp.path(), TASK).unwrap();
    log.append(turn("a1", 2, TokenSource::Driver)).unwrap();
    assert_eq!(replay(tmp.path(), TASK).unwrap().stats.input(), 200);
    assert_eq!(log_text(tmp.path()).lines().count(), 2);
}

/// A bad line that is not the last one is real corruption, reported with its
/// file and line instead of silently skipped.
#[test]
fn a_corrupt_middle_line_names_its_line() {
    let tmp = tempfile::tempdir().unwrap();
    let path = stats_path(tmp.path(), TASK).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        "{\"v\":1,\"t\":\"start\",\"at_ms\":1}\nnot json\n{\"v\":1,\"t\":\"truncated\"}\n",
    )
    .unwrap();
    match replay(tmp.path(), TASK) {
        Err(StatsLogError::Corrupt { line, .. }) => assert_eq!(line, 2),
        other => panic!("expected corruption, got {other:?}"),
    }
}

/// The daemon is the single writer: a second writer on the same task is
/// refused instead of interleaving lines.
#[test]
fn a_second_writer_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let _first = StatsLog::open(tmp.path(), TASK).unwrap();
    assert!(matches!(
        StatsLog::open(tmp.path(), TASK),
        Err(StatsLogError::Locked)
    ));
}

/// Task ids become file names, so unsafe ids fail before any file or
/// directory is created; a task without a log replays as empty.
#[test]
fn unsafe_task_ids_touch_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    for bad in ["../x", "", "A", "a/b"] {
        assert!(matches!(
            StatsLog::open(tmp.path(), bad),
            Err(StatsLogError::InvalidTaskId(_))
        ));
    }
    assert!(!tmp.path().join(STATS_DIR).exists());
    assert_eq!(replay(tmp.path(), TASK).unwrap(), StatsReplay::default());
}

/// Stats reveal what an agent did, so the directory and files are owner-only.
#[cfg(unix)]
#[test]
fn files_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let _log = StatsLog::open(tmp.path(), TASK).unwrap();
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&tmp.path().join(STATS_DIR)), 0o700);
    assert_eq!(mode(&stats_path(tmp.path(), TASK).unwrap()), 0o600);
}

/// A finished test or check run with failures has its own category: it is
/// counted apart from wasted calls, with the same bytes-based estimate, and
/// repeat hashes on a wasted line survive a replay without changing totals.
#[test]
fn failed_tests_are_their_own_category() {
    let dir = tempfile::tempdir().unwrap();
    let mut log = StatsLog::open(dir.path(), TASK).unwrap();
    log.append(StatsRecord::FailedTest {
        agent: "a1".into(),
        turn: 2,
        tool: "shell_cargo".into(),
        bytes: 9,
    })
    .unwrap();
    log.append(StatsRecord::Wasted {
        agent: "a1".into(),
        turn: 2,
        tool: "shell_git".into(),
        reason: WastedReason::Repeated,
        bytes: 4,
        args_sha256: Some("ab".repeat(32)),
        result_sha256: Some("cd".repeat(32)),
    })
    .unwrap();
    drop(log);
    let replay = replay(dir.path(), TASK).unwrap();
    assert_eq!(replay.stats.failed_tests(), 1);
    assert_eq!(replay.stats.failed_test_tokens(), estimate_tokens(9));
    assert_eq!(replay.stats.wasted_calls(), 1);
    let text = log_text(dir.path());
    assert!(text.contains(r#""t":"failed_test""#), "{text}");
    assert!(
        text.contains(&format!(r#""args_sha256":"{}""#, "ab".repeat(32))),
        "{text}"
    );
}

/// A program that starts at that moment holds a copy of every open file until
/// it runs. That copy must not keep the lock of a log that was closed.
#[test]
fn a_closed_log_is_free_even_while_a_copy_of_its_file_is_open() {
    let tmp = tempfile::tempdir().unwrap();
    let first = StatsLog::open(tmp.path(), TASK).unwrap();
    let _copy = first.file.try_clone().unwrap();
    drop(first);
    assert!(StatsLog::open(tmp.path(), TASK).is_ok());
}
