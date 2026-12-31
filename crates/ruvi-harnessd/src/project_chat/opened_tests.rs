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

#[test]
fn a_plan_has_one_line_and_is_no_agent() {
    let message = message();
    message.names_plan("goal-2", "All");
    message.names_plan("goal-2", "All, again");
    for number in 0..MOST_AGENTS {
        let open = || Ok(format!("a-{number}"));
        message.open_one("part", open).unwrap();
    }
    let told = message.close();
    assert_eq!(told.len(), MOST_AGENTS + 1);
    let first: Value = serde_json::from_str(&told[0]).unwrap();
    assert_eq!(first, json!({ "id": "plan:goal-2", "title": "All" }));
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
    let state = |ended, slot: Option<&AgentSlot>| {
        let opened = Opened {
            ended,
            ..Opened::default()
        };
        let entry = Entry {
            root: fx.repo.clone(),
            title: TITLE.to_owned(),
            opened,
            goes_on: false,
        };
        super::state(&entry, slot)
    };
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
        ..Opened::default()
    };
    other[0].opened = Some(ended);
    agents.learn(&fx.repo, &other[0]);
    let listed = agents.list(&fx.sup.agents);
    let expected = json!([{ "id": ID, "repoRoot": fx.repo, "title": TITLE,
        "state": "done", "files": 2, "asks": [] }]);
    assert_eq!(json!(listed), expected);
    agents.forget(&key);
    assert_eq!(agents.change(&key, |_| ()), None);
}

fn call(input: &str) -> Call {
    Call {
        tool: "run".to_owned(),
        summary: String::new(),
        input: input.to_owned(),
        reason: String::new(),
    }
}

/// How the one agent is doing, and how many calls of it wait.
fn doing(agents: &OpenedAgents, running: &AgentTable) -> (String, usize) {
    let listed = agents.list(running);
    let state = listed[0]["state"].as_str().unwrap().to_owned();
    (state, listed[0]["asks"].as_array().unwrap().len())
}

#[test]
fn a_call_waits_for_its_answer_and_then_the_agent_goes_on() {
    let fx = fixture();
    let running = &fx.sup.agents;
    let key = ChatKey::new(&fx.repo, ID).unwrap();
    let agents = OpenedAgents::default();
    assert_eq!(agents.ask(&key, call("a")), None, "the user opened it");
    agents.add(&key, &fx.repo, TITLE);
    assert_eq!(agents.ask(&key, call("a")), Some(Asked::Waits));
    assert_eq!(agents.ask(&key, call("b")), Some(Asked::Waits));
    agents.change(&key, |opened| opened.ended = Some(Ended::Done));
    assert_eq!(doing(&agents, running), ("waiting".to_owned(), 2));

    let answer = |input, allow| agents.answer(&key, &call_hash(&call(input)), allow);
    assert!(answer("c", true).is_err(), "nobody asked for it");
    assert!(answer("a", true).unwrap(), "nothing makes it go on yet");
    assert!(!answer("b", false).unwrap(), "now something does");
    assert!(answer("a", true).is_err(), "it has its answer");
    assert_eq!(doing(&agents, running), ("working".to_owned(), 0));
    assert!(!agents.rests(&key));
    assert_eq!(
        agents.turn_starts(&key),
        [call("a").told(true), call("b").told(false)]
    );
    assert_eq!(agents.ask(&key, call("a")), Some(Asked::Allowed));
    assert_eq!(agents.ask(&key, call("a")), Some(Asked::Waits), "once");
    assert!(agents.rests(&key));
}

#[test]
fn a_yes_that_was_used_is_no_news_and_one_not_used_is_over() {
    let fx = fixture();
    let key = ChatKey::new(&fx.repo, ID).unwrap();
    let agents = OpenedAgents::default();
    agents.add(&key, &fx.repo, TITLE);
    let allow = || {
        agents.ask(&key, call("a"));
        agents.answer(&key, &call_hash(&call("a")), true).unwrap()
    };
    allow();
    // It tried again in the turn that ran.
    assert_eq!(agents.ask(&key, call("a")), Some(Asked::Allowed));
    assert!(!agents.has_news(&key));

    allow();
    assert_eq!(agents.turn_starts(&key).len(), 1);
    assert_eq!(agents.turn_starts(&key), Vec::<String>::new());
    assert_eq!(agents.ask(&key, call("a")), Some(Asked::Waits));
}

#[test]
fn one_that_cannot_go_on_failed_and_keeps_its_answers() {
    let fx = fixture();
    let key = ChatKey::new(&fx.repo, ID).unwrap();
    let agents = OpenedAgents::default();
    agents.add(&key, &fx.repo, TITLE);
    agents.ask(&key, call("a"));
    agents.answer(&key, &call_hash(&call("a")), true).unwrap();
    agents.cannot_go_on(&key);
    let failed = ("failed".to_owned(), 0);
    assert_eq!(doing(&agents, &fx.sup.agents), failed);
    assert_eq!(agents.turn_starts(&key).len(), 1);
}
