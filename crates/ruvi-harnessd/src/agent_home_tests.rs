//! Tests for an agent's private home.

use std::os::unix::fs::PermissionsExt;

use ruvi_harness_sandbox::private_fs::PRIVATE_DIR_MODE;
use serde_json::json;

use super::*;
use crate::config_backends::FixedFile;

fn config(home_files: &serde_json::Value) -> BackendConfig {
    serde_json::from_value(json!({
        "kind": "driver",
        "command": ["agent"],
        "home_files": home_files,
        "home_writable": [".agent/sessions"],
    }))
    .unwrap()
}

fn mode(path: &Path) -> u32 {
    const PERMISSION_BITS: u32 = 0o777;
    fs::metadata(path).unwrap().permissions().mode() & PERMISSION_BITS
}

#[test]
fn the_home_is_read_only_except_the_writable_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let (home, login) = (tmp.path().join("home"), tmp.path().join("login"));
    let memory = tmp.path().join("memory");
    fs::write(&login, "secret").unwrap();
    let config = config(&json!([{ "source": login, "target": ".agent/login" }]));
    let placed = home.join(".agent/login");
    let sessions = home.join(".agent/sessions");
    assert_eq!(
        prepare(&config, &home, &memory).unwrap(),
        AgentHome {
            read_only: vec![(home.clone(), home), (login, placed.clone())],
            writable: vec![(memory.join(".agent%2Fsessions"), sessions.clone())],
        }
    );
    // Only a mount point: the login itself is never copied.
    assert_eq!(fs::read_to_string(&placed).unwrap(), "");
    assert_eq!(mode(&placed), PRIVATE_FILE_MODE);
    assert_eq!(mode(&sessions), PRIVATE_DIR_MODE);
}

/// An agent that could write `.agent` may have left a link where a later
/// config has a directory.
#[test]
fn a_link_an_agent_left_is_never_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let (memory, outside) = (tmp.path().join("memory"), tmp.path().join("outside"));
    fs::create_dir_all(&memory).unwrap();
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, memory.join(".agent%2Fsessions")).unwrap();
    let home = tmp.path().join("home");
    let err = prepare(&config(&json!([])), &home, &memory).unwrap_err();
    assert!(matches!(err, LaunchError::HomeFile(..)));
}

#[test]
fn a_missing_home_file_stops_the_start() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("missing");
    let config = config(&json!([{ "source": source, "target": ".agent/login" }]));
    let err = prepare(&config, &tmp.path().join("home"), tmp.path()).unwrap_err();
    assert!(matches!(err, LaunchError::HomeFile(ref path, _) if path == &source));
    let message = err.to_string();
    assert!(message.contains("was not found"), "{message}");
    assert!(message.contains("home_files"), "{message}");
    assert!(!message.contains("os error"), "{message}");
}

#[test]
fn a_missing_credentials_file_explains_login_and_api_key_inject() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join(".claude/.credentials.json");
    let config = config(&json!([{ "source": source, "target": ".claude/.credentials.json" }]));
    let err = prepare(&config, &tmp.path().join("home"), tmp.path()).unwrap_err();
    let message = err.to_string();
    assert!(message.contains("claude login"), "{message}");
    assert!(message.contains("home_files = []"), "{message}");
    assert!(message.contains("inject"), "{message}");
    assert!(!message.contains("os error"), "{message}");
}

#[test]
fn a_fixed_file_is_written_in_the_read_only_home() {
    const READ_ONLY: u32 = 0o400;
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let mut config = config(&json!([]));
    config.home_fixed = vec![FixedFile {
        target: ".agent/settings.json".to_owned(),
        text: "{}".to_owned(),
    }];
    let mounts = prepare(&config, &home, &tmp.path().join("memory")).unwrap();
    assert_eq!(mounts.read_only, [(home.clone(), home.clone())]);
    let file = home.join(".agent/settings.json");
    assert_eq!(fs::read_to_string(&file).unwrap(), "{}");
    assert_eq!(mode(&file), READ_ONLY);
}
