//! Tests for when the conversation starts again.

use super::*;
use crate::chats::{WhyUnread, WorksFor};
use crate::project_chat::{PROJECT_CHAT, TITLE};

const NOW: u64 = 1_000_000;

/// A chat that was used `ago` seconds ago.
fn chat(ago: u64, talk: Talk) -> Chat {
    Chat {
        id: PROJECT_CHAT.to_owned(),
        backend: "one".to_owned(),
        session_id: "s-1".to_owned(),
        title: Some(TITLE.to_owned()),
        last_used: NOW - ago,
        remade: false,
        reviewed: None,
        reviewed_test: false,
        model: None,
        unread: false,
        why_unread: WhyUnread::default(),
        memory: 3,
        works_for: WorksFor::default(),
        plan_task: None,
        talk,
        opened: None,
    }
}

fn starts(chat: &Chat, agent: &str) -> bool {
    let choice = ModelChoice {
        agent: agent.to_owned(),
        model: Some("small".to_owned()),
    };
    starts_again(chat, &choice, NOW)
}

/// Another model of the same agent can go on, and has the cache of nothing
/// else to lose.
#[test]
fn a_short_talk_that_goes_on_stays_the_same() {
    let talk = Talk {
        answers: MANY_ANSWERS - 1,
        tokens: BIG_TOKENS - 1,
    };
    assert!(!starts(&chat(PAUSE_SECS - 1, talk), "one"));
}

#[test]
fn a_pause_a_big_talk_and_another_agent_start_a_new_one() {
    let small = Talk::default();
    assert!(starts(&chat(PAUSE_SECS, small), "one"));
    assert!(starts(&chat(0, small), "two"));
    let big = Talk {
        tokens: BIG_TOKENS,
        ..small
    };
    assert!(starts(&chat(0, big), "one"));
    let many = Talk {
        answers: MANY_ANSWERS,
        ..small
    };
    assert!(starts(&chat(0, many), "one"));
}

#[test]
fn a_new_talk_has_nothing_of_the_old_one() {
    let mut chat = chat(
        0,
        Talk {
            answers: 2,
            tokens: 9,
        },
    );
    start_again(&mut chat);
    assert!(!chat.has_session());
    assert_eq!((chat.memory, chat.talk), (4, Talk::default()));
}

/// Three requests of about 1,000 tokens are a conversation of 1,000, not of
/// 3,000.
#[test]
fn its_size_is_what_one_request_read() {
    let spent = Amount {
        tokens: 600,
        cached_tokens: 2_400,
        cost_micros: 0,
    };
    let after = Talk::default().after(spent, 2);
    assert_eq!((after.answers, after.tokens), (1, 1_000));
    assert_eq!(after.after(Amount::default(), 0).tokens, 0);
}
