use std::os::unix::fs::PermissionsExt as _;

use collective::private_fs::PRIVATE_FILE_MODE;

use super::super::tests::{Fixture, LONG, fixture, key};
use super::*;

const GOAL: &str = "Fix the counter";
const PERMISSION_BITS: u32 = 0o777;

/// Notes in the capsule of chat `key` that a turn ended.
fn turn(f: &Fixture, key: &ChatKey, on_disk: bool) -> Option<TaskCapsule> {
    let count = |capsule: &mut TaskCapsule| capsule.turn_count += 1;
    f.chats.change_capsule(key, GOAL, on_disk, count).unwrap();
    f.chats.capsule(key)
}

fn file(f: &Fixture, key: &ChatKey) -> std::path::PathBuf {
    f.chats.dir(key).join(CAPSULE_FILE)
}

#[test]
fn the_next_daemon_goes_on_with_it_and_only_the_user_reads_it() {
    let f = fixture();
    let chat = f.chat("claude-1", 0);
    assert_eq!(f.chats.capsule(&chat), None);
    turn(&f, &chat, true);
    let kept = turn(&f, &chat, true).unwrap();
    assert_eq!((kept.goal.as_str(), kept.turn_count), (GOAL, 2));
    assert_eq!(Chats::new(f.dir.path()).capsule(&chat), Some(kept));
    let mode = fs::metadata(file(&f, &chat)).unwrap().permissions().mode();
    assert_eq!(mode & PERMISSION_BITS, PRIVATE_FILE_MODE);
}

#[test]
fn off_disk_it_is_known_only_to_this_daemon() {
    let f = fixture();
    let chat = f.chat("claude-1", 0);
    assert!(turn(&f, &chat, false).is_some());
    assert!(!file(&f, &chat).exists());
    assert_eq!(Chats::new(f.dir.path()).capsule(&chat), None);
}

/// The next chat can get the same id, but not the same task.
#[test]
fn it_goes_with_its_chat_and_the_next_one_is_another_task() {
    let f = fixture();
    let chat = f.chat("claude-1", 0);
    let first = turn(&f, &chat, true).unwrap();
    f.chats.delete(&f.chats.hold(&chat).unwrap()).unwrap();
    // A turn that was still ending.
    assert_eq!(turn(&f, &chat, true), None);
    assert!(!f.chats.dir(&chat).exists());

    std::thread::sleep(std::time::Duration::from_millis(2));
    f.chat("claude-1", 0);
    assert_ne!(turn(&f, &chat, true).unwrap().task_id, first.task_id);
}

#[test]
fn a_chat_that_expires_takes_it_along() {
    let f = fixture();
    let old = f.chat("claude-1", u64::from(LONG) + 1);
    turn(&f, &old, true);
    f.chats.tidy_all(LONG, |_| false).unwrap();
    assert_eq!(f.chats.capsule(&old), None);
}

#[test]
fn a_damaged_one_does_not_stop_the_next_turn() {
    let f = fixture();
    let chat = f.chat("claude-1", 0);
    fs::write(file(&f, &chat), "{").unwrap();
    assert_eq!(turn(&f, &chat, true).unwrap().turn_count, 1);
}

/// The longest id an agent can have still names a task.
#[test]
fn every_chat_can_have_one() {
    let f = fixture();
    let id = format!("{}-{}", "x".repeat(32), 999_999);
    let chat = key(&id);
    f.chat(&id, 0);
    assert!(turn(&f, &chat, true).is_some());
}
