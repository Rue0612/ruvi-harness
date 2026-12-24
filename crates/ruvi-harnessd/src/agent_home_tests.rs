//! Tests for an agent's private home.

use serde_json::json;

use super::*;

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
    fs::write(&login, "secret").unwrap();
    let config = config(&json!([{ "source": login, "target": ".agent/login" }]));
    let placed = home.join(".agent/login");
    let sessions = home.join(".agent/sessions");
    assert_eq!(
        prepare(&config, &home).unwrap(),
        AgentHome {
            read_only: vec![(home.clone(), home), (login, placed.clone())],
            writable: vec![sessions.clone()],
        }
    );
    // Only a mount point: the login itself is never copied.
    assert_eq!(fs::read_to_string(&placed).unwrap(), "");
    assert_eq!(mode(&placed), PRIVATE_FILE_MODE);
    assert_eq!(mode(&sessions), PRIVATE_DIR_MODE);
}

#[test]
fn a_missing_home_file_stops_the_start() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("missing");
    let config = config(&json!([{ "source": source, "target": ".agent/login" }]));
    let err = prepare(&config, &tmp.path().join("home")).unwrap_err();
    assert!(matches!(err, LaunchError::HomeFile(path, _) if path == source));
}
