//! Tests for an agent's private home.

use std::os::unix::fs::PermissionsExt;

use ruvi_harness_sandbox::private_fs::PRIVATE_DIR_MODE;
use serde_json::json;

use super::*;
use crate::config_backends::FixedFile;

fn config() -> BackendConfig {
    serde_json::from_value(json!({
        "kind": "driver",
        "command": ["agent"],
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
    let home = tmp.path().join("home");
    let memory = tmp.path().join("memory");
    let sessions = home.join(".agent/sessions");
    assert_eq!(
        prepare(&config(), &home, &memory).unwrap(),
        AgentHome {
            read_only: vec![(home.clone(), home)],
            writable: vec![(memory.join(".agent%2Fsessions"), sessions.clone())],
        }
    );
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
    let err = prepare(&config(), &home, &memory).unwrap_err();
    assert!(matches!(err, LaunchError::HomeFile(..)));
}

#[test]
fn a_fixed_file_is_written_in_the_read_only_home() {
    const READ_ONLY: u32 = 0o400;
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let mut config = config();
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

/// The writable directory is mounted over the home's, so a file fixed in it
/// is mounted again, on top, at a place that is really a file.
#[test]
fn a_fixed_file_in_a_writable_directory_is_mounted_over_it() {
    const TEXT: &str = "{}";
    let tmp = tempfile::tempdir().unwrap();
    let (memory, outside) = (tmp.path().join("memory"), tmp.path().join("outside"));
    let kept = memory.join(".agent%2Fsessions/locked.json");
    let mut config = config();
    config.home_fixed = vec![FixedFile {
        target: ".agent/sessions/locked.json".to_owned(),
        text: TEXT.to_owned(),
    }];
    fs::write(&outside, "").unwrap();
    // What an earlier agent may have left there, before the file was fixed.
    let left: [&dyn Fn(); 4] = [
        &|| {},
        &|| std::os::unix::fs::symlink(&outside, &kept).unwrap(),
        &|| fs::create_dir_all(kept.join("in")).unwrap(),
        &|| fs::write(&kept, "old").unwrap(),
    ];
    for (number, leave) in left.iter().enumerate() {
        let _ = crate::worktrees::closed::delete(&kept);
        fs::create_dir_all(kept.parent().unwrap()).unwrap();
        leave();
        let home = tmp.path().join(format!("home-{number}"));
        let mounts = prepare(&config, &home, &memory).unwrap();
        let file = home.join(".agent/sessions/locked.json");
        assert_eq!(
            mounts.read_only,
            [(home.clone(), home.clone()), (file.clone(), file.clone())]
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), TEXT);
        assert!(fs::symlink_metadata(&kept).unwrap().is_file(), "{number}");
    }
    assert_eq!(fs::read_to_string(&outside).unwrap(), "");
}
