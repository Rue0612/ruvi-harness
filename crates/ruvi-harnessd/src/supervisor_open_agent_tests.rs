//! Tests for what an agent gets that the project's chat opens.

use serde_json::json;

use super::*;
use crate::project_chat::PROJECT_CHAT;
use crate::test_agent::{Fixture, fixture};

#[test]
fn a_part_is_one_visible_line() {
    assert_eq!(part(" fix\n the counter ").unwrap(), "fix the counter");
    assert!(part(" \n").is_err());
    assert!(part(&"x".repeat(PART_CHARS)).is_ok());
    assert!(part(&"x".repeat(PART_CHARS + 1)).is_err());
}

/// A daemon whose project has one saved file.
fn with_a_file() -> Fixture {
    let fx = fixture();
    std::fs::create_dir(fx.repo.join("src")).unwrap();
    std::fs::write(fx.repo.join("src/lib.rs"), "fn a() {}\n").unwrap();
    fx
}

fn told(fx: &Fixture, places: &[&str]) -> Result<String, String> {
    let places: Vec<String> = places.iter().map(|place| (*place).to_owned()).collect();
    fx.sup.brief(&fx.repo, "p", &places)
}

#[test]
fn an_agent_starts_from_what_the_project_has() {
    let fx = with_a_file();
    assert_eq!(told(&fx, &[]).unwrap(), "Your part: p");
    for place in ["src/lib.rs", "src/lib.rs:120", "src", "src/"] {
        let expected = format!("Your part: p\nStart from: {place}");
        assert_eq!(told(&fx, &[place]).unwrap(), expected);
    }
    let both = told(&fx, &["src", "src/lib.rs:1"]).unwrap();
    assert!(both.ends_with("Start from: src, src/lib.rs:1"), "{both}");
}

#[test]
fn a_place_that_is_not_there_opens_nothing() {
    let fx = with_a_file();
    let long = "x".repeat(PLACE_BYTES + 1);
    for wrong in [
        "",
        "/etc/passwd",
        "../x",
        "src/../../x",
        "./src",
        "src\nlib.rs",
        &long,
        "src/other.rs",
        "src/*",
        "lib.rs",
        "src/lib.rs/",
        "src/lib.rs:",
        "src/lib.rs:one",
        "src/lib.rs:1 and more words",
        "words that name no file",
        ".git/config",
    ] {
        assert!(told(&fx, &[wrong]).is_err(), "{wrong}");
        assert!(told(&fx, &["src", wrong]).is_err(), "{wrong}");
    }
    assert!(told(&fx, &["src"; MOST_PLACES + 1]).is_err());
}

#[test]
fn the_users_words_come_first_and_whole() {
    let told = prompt("do\n  both", "Your part: a");
    assert!(told.starts_with("do\n  both\n\n("), "{told}");
    assert!(told.contains("The next line is from the AI"), "{told}");
    assert!(told.ends_with("\nYour part: a)"), "{told}");
    let told = prompt("do both", "Your part: a\nStart from: b");
    assert!(told.contains("The next 2 lines are from the AI"), "{told}");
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
    let _answer = fx.sup.project_chats.answer(&key, Some(Arc::new(message)));
    let asked = serde_json::from_str(r#"{ "task": "a" }"#).unwrap();
    let refused = fx.sup.open_from_chat(&key, &fx.repo, &asked);
    assert_eq!(refused.unwrap_err(), ABOUT_A_GOAL);
}
