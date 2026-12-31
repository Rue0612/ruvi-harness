//! Tests for the project's chat that need no agent.

use std::path::Path;

use serde_json::{Value, json};

use super::*;
use crate::chats::{CHATS_DIR, DAY};
use crate::config::HarnessConfig;
use crate::test_agent::{Fixture, ID, fixture_with_config};

/// A daemon with two agents in its config, that keeps chats for `days`.
fn fixture(days: u32) -> Fixture {
    let agent = json!({ "kind": "driver", "command": ["/none"] });
    let table = json!({ "saved_chats_days": days, "agents": { "one": agent, "two": agent } });
    let (config, problem) = HarnessConfig::from_value(&table);
    assert_eq!(problem, None);
    fixture_with_config(config)
}

fn call(fx: &Fixture, method: &str, more: &Value) -> Result<Value, i64> {
    let mut params = json!({ "id": PROJECT_CHAT });
    let more = more.as_object().unwrap().clone();
    params.as_object_mut().unwrap().extend(more);
    fx.call(method, &params)
}

fn open(fx: &Fixture, create: bool) -> Value {
    call(fx, "project_chat/open", &json!({ "create": create })).unwrap()
}

fn save(fx: &Fixture, number: u64, text: &str) {
    let block = json!({ "writer": "a", "block": number, "kind": "user", "text": text, "at": 1 });
    let saved = call(fx, "chat/save", &json!({ "blocks": [block] })).unwrap();
    assert_eq!(saved["saved"], true);
}

fn texts(fx: &Fixture) -> Vec<String> {
    let read = call(fx, "chat/read", &json!({})).unwrap();
    let blocks = read["blocks"].as_array().unwrap().iter();
    blocks
        .map(|block| block["text"].as_str().unwrap().to_owned())
        .collect()
}

fn key(fx: &Fixture) -> ChatKey {
    ChatKey::new(&fx.repo, PROJECT_CHAT).unwrap()
}

#[test]
fn a_project_has_its_chat_once_something_was_written() {
    let fx = fixture(30);
    let before = open(&fx, false);
    assert_eq!(
        (&before["isThere"], &before["id"]),
        (&json!(false), &json!(PROJECT_CHAT))
    );
    assert_eq!(open(&fx, true)["isThere"], true);
    assert_eq!(open(&fx, false)["isThere"], true);
}

#[test]
fn its_ai_is_the_orchestrators() {
    let fx = fixture(30);
    let ai = |fx: &Fixture| {
        let opened = open(fx, true);
        (opened["agent"].clone(), opened["model"].clone())
    };
    assert_eq!(
        ai(&fx),
        (json!("one"), Value::Null),
        "the first of the config"
    );
    last_agent::save(&fx.sup.shared, "two").unwrap();
    assert_eq!(ai(&fx), (json!("two"), Value::Null), "the one started last");
    let set = json!({ "agent": "one", "model": "small" });
    call(&fx, "agent/model", &set).unwrap();
    assert_eq!(ai(&fx), (json!("one"), json!("small")));
    let listed = call(&fx, "model/list", &json!({})).unwrap();
    assert_eq!(listed["orchestrator"], set);
}

#[test]
fn without_an_agent_it_says_so() {
    let fx = crate::test_agent::fixture();
    let refused = call(&fx, "project_chat/open", &json!({ "create": true }));
    assert_eq!(refused, Err(AGENT_ERROR));
    let refused = call(&fx, "agent/prompt", &json!({ "prompt": "hello" }));
    assert_eq!(refused, Err(AGENT_ERROR));
}

/// Going on with it as with another chat would start an agent that writes.
#[test]
fn no_other_way_starts_its_agent() {
    let fx = fixture(30);
    open(&fx, true);
    assert_eq!(call(&fx, "chat/continue", &json!({})), Err(INVALID_PARAMS));
}

#[test]
fn each_message_expires_alone_by_the_time_the_daemon_got_it() {
    let fx = fixture(30);
    open(&fx, true);
    save(&fx, 1, "new");
    // A client can't say when that was.
    fx.sup.tidy_chats();
    assert_eq!(texts(&fx), ["new"]);
    let old = now() - 31 * DAY.as_secs();
    let block = Block {
        writer: "a".to_owned(),
        block: 2,
        kind: "user".to_owned(),
        text: "old".to_owned(),
        names: None,
        at: Some(old),
    };
    fx.sup.chats.save(&key(&fx), &[block]).unwrap();
    fx.sup.tidy_chats();
    assert_eq!(texts(&fx), ["new"]);
}

/// The provider keeps files of its own about the conversation.
#[test]
fn after_a_pause_the_providers_conversation_goes() {
    let fx = fixture(30);
    open(&fx, true);
    let key = key(&fx);
    let used = |ago: u64| {
        let used = |chat: &mut Chat| (chat.unread, chat.last_used) = (false, now() - ago);
        fx.sup.chats.change(&key, used).unwrap();
        fx.sup.tidy_chats();
    };
    let memory = fx.sup.chats.memory_dir(&key, 0);
    std::fs::create_dir(&memory).unwrap();
    used(60);
    assert!(memory.exists());
    used(2 * 60 * 60);
    assert!(!memory.exists());
    assert!(!fx.sup.chats.load(&key).unwrap().has_session());
}

fn holds(dir: &Path, text: &str) -> bool {
    std::fs::read_dir(dir).unwrap().flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            holds(&path, text)
        } else {
            String::from_utf8_lossy(&std::fs::read(path).unwrap()).contains(text)
        }
    })
}

#[test]
fn with_no_days_its_messages_are_only_in_memory() {
    let fx = fixture(0);
    open(&fx, true);
    save(&fx, 1, "a secret");
    assert_eq!(texts(&fx), ["a secret"]);
    assert!(!holds(
        &fx.tmp.path().join("data").join(CHATS_DIR),
        "a secret"
    ));
    // The hourly cleaning leaves what the user can still read.
    fx.sup.tidy_chats();
    assert_eq!(open(&fx, false)["isThere"], true);
    assert_eq!(texts(&fx), ["a secret"]);
}

#[test]
fn the_user_can_delete_it() {
    for days in [0, 30] {
        let fx = fixture(days);
        open(&fx, true);
        save(&fx, 1, "gone");
        call(&fx, "chat/delete", &json!({ "stop_if_running": true })).unwrap();
        assert_eq!(open(&fx, false)["isThere"], false);
        assert_eq!(fx.sup.project_blocks(&key(&fx)), []);
        assert!(
            fx.sup
                .chats
                .load(&ChatKey::new(&fx.repo, ID).unwrap())
                .is_ok()
                || days == 0
        );
    }
}
