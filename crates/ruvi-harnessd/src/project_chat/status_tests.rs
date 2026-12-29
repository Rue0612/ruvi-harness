//! Tests for what the project's chat is told about the others.

use collective::capsule::Check;
use serde_json::json;

use super::*;
use crate::test_agent::{ID, TITLE, fixture};

#[test]
fn a_goal_is_one_line_whatever_it_is_called() {
    let goal = json!({ "name": "Two\nlines\u{200b}", "state": "running", "done": 1, "total": 3,
        "paused": "no usage left" });
    assert_eq!(
        goal_line(&goal),
        "- goal \"Two lines\\u200b\" is running; 1 of 3 tasks done; paused: no usage left"
    );
}

#[test]
fn every_open_agent_of_the_project_has_a_line_and_closed_ones_are_named() {
    let fx = fixture();
    assert_eq!(fx.sup.project_lines(&fx.repo), [NOTHING]);
    let closed = fx.sup.project_status(&fx.repo);
    assert!(closed.contains(&format!("{ID} is closed; its task: \"{TITLE}\"")));

    fx.attach_running_agent();
    let line = format!("- agent {ID} (claude) waits for a message; its task: \"{TITLE}\"");
    assert_eq!(fx.sup.project_lines(&fx.repo), [line.as_str()]);
    assert_eq!(fx.sup.project_status(&fx.repo), line, "named once");
    let elsewhere = fx.sup.project_lines(Path::new("/elsewhere"));
    assert_eq!(elsewhere, [NOTHING], "another project says nothing");
}

#[test]
fn the_work_of_an_agent_is_told_without_paths_of_the_computer_or_sessions() {
    let fx = fixture();
    assert!(fx.sup.work_of(&fx.repo, ID).is_err());
    assert!(fx.sup.work_of(&fx.repo, "../../etc").is_err());
    let key = ChatKey::new(&fx.repo, ID).unwrap();
    let change = |capsule: &mut TaskCapsule| {
        capsule.turn_count = 2;
        capsule.changed_files = vec!["src/a.rs".to_owned()];
        capsule.checks = vec![Check {
            command: "cargo test".to_owned(),
            passed: false,
        }];
        let session = ("claude".to_owned(), "secret-session".to_owned());
        capsule.provider_sessions.extend([session]);
    };
    fx.sup
        .chats
        .change_capsule(&key, TITLE, true, change)
        .unwrap();
    assert_eq!(
        fx.sup.work_of(&fx.repo, ID).unwrap(),
        format!(
            "{ID}: \"{TITLE}\"\nmessages answered: 2\n\
             files changed and not reviewed yet: 1\n- src/a.rs\ncheck failed: cargo test\n"
        )
    );
}
