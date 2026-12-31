//! Tests for what an agent gets that the project's chat opens.

use serde_json::json;

use super::*;
use crate::project_chat::PROJECT_CHAT;
use crate::test_agent::fixture;

#[test]
fn a_part_is_one_visible_line() {
    assert_eq!(part(" fix\n the counter ").unwrap(), "fix the counter");
    assert!(part(" \n").is_err());
    assert!(part(&"x".repeat(PART_CHARS)).is_ok());
    assert!(part(&"x".repeat(PART_CHARS + 1)).is_err());
}

#[test]
fn places_stay_in_the_project() {
    let brief = |place: &str| super::brief("p", &[place.to_owned()]);
    let told = brief("src/lib.rs:120").unwrap();
    assert_eq!(told, "Your part: p\nStart from: src/lib.rs:120");
    let long = "x".repeat(PLACE_BYTES + 1);
    for wrong in ["", "/etc/passwd", "../x", "a/../../x", "./a", "a\nb", &long] {
        assert!(brief(wrong).is_err(), "{wrong}");
    }
    let many = vec!["a".to_owned(); MOST_PLACES + 1];
    assert!(super::brief("p", &many).is_err());
}

#[test]
fn the_users_words_come_first_and_whole() {
    let told = prompt("do\n  both", "Your part: a");
    assert!(told.starts_with("do\n  both\n\n("), "{told}");
    assert!(told.ends_with("Your part: a)"), "{told}");
}

#[test]
fn no_agent_opens_without_a_message() {
    let fx = fixture();
    let key = ChatKey::new(&fx.repo, PROJECT_CHAT).unwrap();
    let asked = serde_json::from_str(r#"{ "task": "a" }"#).unwrap();
    let refused = fx.sup.open_from_chat(&key, &fx.repo, &asked);
    assert_eq!(refused.unwrap_err(), NO_MESSAGE);
}

/// A goal's work goes by its plan, not beside it.
#[test]
fn a_message_about_a_goal_opens_no_agent() {
    let fx = fixture();
    let key = ChatKey::new(&fx.repo, PROJECT_CHAT).unwrap();
    let req = json!({ "repoPath": fx.repo, "id": PROJECT_CHAT, "prompt": "do it" });
    let about = Some("the goal".to_owned());
    let message = Message::new(&serde_json::from_value(req).unwrap()).about(about);
    let _answer = fx.sup.project_chats.answer(&key, Arc::new(message));
    let asked = serde_json::from_str(r#"{ "task": "a" }"#).unwrap();
    let refused = fx.sup.open_from_chat(&key, &fx.repo, &asked);
    assert_eq!(refused.unwrap_err(), ABOUT_A_GOAL);
}
