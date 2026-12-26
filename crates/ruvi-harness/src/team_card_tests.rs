use serde_json::json;

use super::*;

fn ask(tasks: u64, at_once: u64, speedup: u64) -> Value {
    json!({
        "id": "a-1",
        "goal": "Tokens in the chat list",
        "tasks": tasks,
        "atOnce": at_once,
        "speedupPercent": speedup,
        "timeoutSecs": 60,
    })
}

#[test]
fn the_card_says_what_several_agents_would_gain() {
    for (ask, gain) in [
        (
            ask(1, 1, 100),
            "1 task.\nSeveral agents would not be faster",
        ),
        (
            ask(3, 1, 100),
            "3 tasks, one after the other.\nSeveral agents would not be faster",
        ),
        (
            ask(3, 2, 129),
            "3 tasks, up to 2 at once.\nSeveral agents would be at most 1.2 times as fast",
        ),
    ] {
        let expected =
            format!("Goal: Tokens in the chat list\n{gain}, and would spend more tokens.");
        assert_eq!(message(&ask), expected);
    }
}

#[test]
fn one_agent_comes_first_and_closing_the_card_picks_nothing() {
    let card = card(
        &ask(3, 2, 129),
        ChatBlockRef {
            tab: ruvi_plugin_sdk::protocol::TabRef(1),
            block: 2,
        },
    );
    let ids: Vec<&str> = card.choices.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["one_agent", "team"]);
    assert_eq!(card.default_id.as_deref(), Some("one_agent"));
    assert_eq!(card.cancel_id, None);
    assert!(card.chat.is_some());
}

#[test]
fn the_chat_keeps_how_the_card_ended() {
    let ask = ask(1, 1, 100);
    let last = |ended| {
        let words = words(&ask, Some(&ended));
        words.lines().last().unwrap().to_owned()
    };
    assert_eq!(
        last(Ok(TeamChoice::OneAgent)),
        "chosen: One agent, start now"
    );
    assert_eq!(last(Err(AskOutcome::Denied)), NOT_CHOSEN);
    assert_eq!(
        last(Err(AskOutcome::TimedOut { timeout_secs: 60 })),
        "not chosen, nothing started: timed out after 60s"
    );
}
