//! Tests for the agents that the project's chat opened.

use serde_json::json;

use super::*;
use crate::test_agent::{ID, TITLE, fixture};

fn message() -> Message {
    let req = json!({ "repoPath": "/p", "id": "project", "prompt": "do it" });
    Message::new(&serde_json::from_value(req).unwrap())
}

#[test]
fn a_message_opens_agents_until_its_answer_ends() {
    let message = message();
    message
        .open_one("a", || Err("no place".to_owned()))
        .unwrap_err();
    for number in 0..MOST_AGENTS {
        let id = message.open_one("part", || Ok(format!("a-{number}")));
        assert_eq!(id.unwrap(), format!("a-{number}"));
    }
    let never = || -> Result<String, String> { panic!("one too many") };
    assert!(message.open_one("b", never).unwrap_err().contains('5'));

    let told = message.close();
    assert_eq!(told.len(), MOST_AGENTS);
    let first: Value = serde_json::from_str(&told[0]).unwrap();
    assert_eq!(first, json!({ "id": "a-0", "title": "part" }));
    let over = message.open_one("c", never).unwrap_err();
    assert_eq!(over, "the answer is over");
}

/// The second call waits while the first agent starts, and the user cancels
/// meanwhile.
#[test]
fn no_agent_opens_once_the_user_cancelled() {
    let message = message();
    let cancels = || {
        message.cancelled.store(true, Ordering::Release);
        Ok("a-1".to_owned())
    };
    message.open_one("a", cancels).unwrap();
    let never = || -> Result<String, String> { panic!("it was cancelled") };
    let refused = message.open_one("b", never).unwrap_err();
    assert_eq!(refused, CANCELLED_BY_USER);
    assert_eq!(message.close().len(), 1);
}

#[test]
fn a_state_comes_from_the_agent_and_then_from_how_it_ended() {
    let fx = fixture();
    let slot = fx.attach_running_agent();
    assert_eq!(state(None, Some(&slot)), "working", "its turn is to start");
    assert_eq!(state(Some(Ended::Done), Some(&slot)), "done");
    {
        let _turn = slot.activity.turn("again");
        assert_eq!(state(Some(Ended::Done), Some(&slot)), "working");
    }
    assert_eq!(state(Some(Ended::Done), None), "done");
    assert_eq!(state(Some(Ended::Failed), None), "failed");
    assert_eq!(state(Some(Ended::Stopped), None), "stopped");
    assert_eq!(state(None, None), "stopped", "it was cut short");
}

#[test]
fn saved_chats_tell_which_agents_were_opened() {
    let fx = fixture();
    let key = ChatKey::new(&fx.repo, ID).unwrap();
    let agents = OpenedAgents::default();
    let saved = || fx.sup.chats.list(&fx.repo).unwrap();
    let mut other = saved();
    assert!(agents.read(&fx.repo, saved));
    assert!(!agents.read(&fx.repo, saved), "once");
    assert!(!agents.has(&key), "the user opened it");

    let ended = Opened {
        ended: Some(Ended::Done),
        files: 2,
    };
    other[0].opened = Some(ended);
    agents.learn(&fx.repo, &other[0]);
    let listed = agents.list(&fx.sup.agents);
    let expected = json!([{ "id": ID, "repoRoot": fx.repo, "title": TITLE,
        "state": "done", "files": 2 }]);
    assert_eq!(json!(listed), expected);
    agents.forget(&key);
    assert_eq!(agents.change(&key, |_| ()), None);
}
