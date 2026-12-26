use ruvi_harness_sandbox::private_fs::PRIVATE_DIR_MODE;

use super::*;
use crate::supervisor::CHAT_ERROR;

fn mode(path: &Path) -> u32 {
    const PERM_BITS: u32 = 0o777;
    fs::metadata(path).unwrap().permissions().mode() & PERM_BITS
}

#[test]
fn off_by_default_enriches_inline_without_writing_to_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let agent_dir = data_dir.join("agents/proj/agent-0");
    fs::create_dir_all(&agent_dir).unwrap();
    fs::write(agent_dir.join(AGENT_LOG), "line A\nfatal: boom\n").unwrap();

    let (code, msg) = enrich_agent_error(
        &data_dir,
        "proj",
        "agent-0",
        &agent_dir,
        0,
        (AGENT_ERROR, "backend failed".to_owned()),
    );
    fs::remove_dir_all(&agent_dir).unwrap();

    assert_eq!(code, AGENT_ERROR);
    assert_eq!(msg, "backend failed (stderr: line A | fatal: boom)");
    assert!(!data_dir.join(LAUNCH_LOGS_DIR).exists());
}

#[test]
fn off_by_default_does_not_duplicate_existing_stderr_snippet() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let agent_dir = data_dir.join("agents/proj/agent-0b");
    fs::create_dir_all(&agent_dir).unwrap();
    fs::write(agent_dir.join(AGENT_LOG), "missing token\n").unwrap();

    let (code, msg) = enrich_agent_error(
        &data_dir,
        "proj",
        "agent-0b",
        &agent_dir,
        0,
        (AGENT_ERROR, "driver failed: missing token".to_owned()),
    );
    assert_eq!(code, AGENT_ERROR);
    assert_eq!(msg, "driver failed: missing token");
    assert!(!data_dir.join(LAUNCH_LOGS_DIR).exists());
}

#[test]
fn opt_in_preserves_bounded_log_with_private_permissions_and_enriches_error() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let agent_dir = data_dir.join("agents/proj/agent-1");
    fs::create_dir_all(&agent_dir).unwrap();
    let mut big = "old line\n".repeat(10_000);
    big.push_str("line A\nline B\nfatal: boom\n");
    fs::write(agent_dir.join(AGENT_LOG), &big).unwrap();

    let (code, msg) = enrich_agent_error(
        &data_dir,
        "proj",
        "agent-1",
        &agent_dir,
        7,
        (AGENT_ERROR, "backend failed".to_owned()),
    );
    fs::remove_dir_all(&agent_dir).unwrap();

    assert_eq!(code, AGENT_ERROR);
    assert!(msg.contains("backend failed"), "{msg}");
    assert!(msg.contains("line A | line B | fatal: boom"), "{msg}");
    let saved = data_dir.join("launch-logs/proj/agent-1.log");
    assert!(msg.contains(&saved.display().to_string()), "{msg}");
    assert!(saved.exists());
    assert_eq!(mode(&data_dir.join("launch-logs")), PRIVATE_DIR_MODE);
    assert_eq!(mode(&data_dir.join("launch-logs/proj")), PRIVATE_DIR_MODE);
    assert_eq!(mode(&saved), PRIVATE_FILE_MODE);
    let kept = fs::read_to_string(&saved).unwrap();
    assert!(kept.len() <= MAX_PRESERVED_LOG_BYTES);
    assert!(kept.ends_with("fatal: boom\n"));
}

#[test]
fn skips_empty_or_missing_logs_and_non_agent_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let agent_dir = data_dir.join("agents/proj/agent-2");
    fs::create_dir_all(&agent_dir).unwrap();

    let err = enrich_agent_error(
        &data_dir,
        "proj",
        "agent-2",
        &agent_dir,
        7,
        (AGENT_ERROR, "launch failed".to_owned()),
    );
    assert_eq!(err, (AGENT_ERROR, "launch failed".to_owned()));

    fs::write(agent_dir.join(AGENT_LOG), "   \n\n").unwrap();
    let err = enrich_agent_error(
        &data_dir,
        "proj",
        "agent-2",
        &agent_dir,
        7,
        (AGENT_ERROR, "launch failed".to_owned()),
    );
    assert_eq!(err, (AGENT_ERROR, "launch failed".to_owned()));

    fs::write(agent_dir.join(AGENT_LOG), "real error\n").unwrap();
    let err = enrich_agent_error(
        &data_dir,
        "proj",
        "agent-2",
        &agent_dir,
        7,
        (CHAT_ERROR, "chat store failed".to_owned()),
    );
    assert_eq!(err, (CHAT_ERROR, "chat store failed".to_owned()));
}

#[test]
fn avoids_duplicating_stderr_snippet_already_in_error_message() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let agent_dir = data_dir.join("agents/proj/agent-3");
    fs::create_dir_all(&agent_dir).unwrap();
    fs::write(agent_dir.join(AGENT_LOG), "missing token\n").unwrap();

    let (_, msg) = enrich_agent_error(
        &data_dir,
        "proj",
        "agent-3",
        &agent_dir,
        7,
        (AGENT_ERROR, "driver failed: missing token".to_owned()),
    );
    assert!(!msg.contains("stderr:"), "{msg}");
    assert!(msg.contains("log:"), "{msg}");
}

#[test]
fn refuses_symlink_agent_log() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let agent_dir = data_dir.join("agents/proj/agent-4");
    fs::create_dir_all(&agent_dir).unwrap();
    let outside = tmp.path().join("secret.txt");
    fs::write(&outside, "top-secret\n").unwrap();
    std::os::unix::fs::symlink(&outside, agent_dir.join(AGENT_LOG)).unwrap();

    let err = enrich_agent_error(
        &data_dir,
        "proj",
        "agent-4",
        &agent_dir,
        7,
        (AGENT_ERROR, "launch failed".to_owned()),
    );
    assert_eq!(err, (AGENT_ERROR, "launch failed".to_owned()));
    assert!(!data_dir.join(LAUNCH_LOGS_DIR).exists());
}

#[test]
fn tidy_expires_old_logs_and_cleans_empty_dirs() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let saved = save_failure_log(&data_dir, "proj", "agent-5", b"boom\n").unwrap();
    let written = fs::symlink_metadata(&saved).unwrap().modified().unwrap();

    // Still within the 7-day retention window.
    tidy_all_at(&data_dir, 7, written + DAY.saturating_mul(6)).unwrap();
    assert!(saved.exists());

    // Past the 7-day retention window: file and empty parent dirs are removed.
    tidy_all_at(
        &data_dir,
        7,
        written + DAY.saturating_mul(7) + Duration::from_secs(1),
    )
    .unwrap();
    assert!(!saved.exists());
    assert!(!data_dir.join("launch-logs/proj").exists());
    assert!(!data_dir.join("launch-logs").exists());
}

#[test]
fn tidy_with_zero_days_removes_leftover_logs_immediately() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let saved = save_failure_log(&data_dir, "proj", "agent-6", b"boom\n").unwrap();
    assert!(saved.exists());

    tidy_all(&data_dir, 0).unwrap();
    assert!(!saved.exists());
    assert!(!data_dir.join(LAUNCH_LOGS_DIR).exists());
}
