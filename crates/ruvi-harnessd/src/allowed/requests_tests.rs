use std::time::SystemTime;

use super::*;

const LIMITS: AccessLimits = AccessLimits {
    waiting: 1,
    each_task: 2,
};

fn who(agent: &str) -> Who {
    Who {
        root: PathBuf::from("/project"),
        agent: agent.to_owned(),
    }
}

fn command(text: &str) -> Allowed {
    let tmp = tempfile::tempdir().unwrap();
    Allowed::new(text, tmp.path(), SystemTime::now()).unwrap()
}

fn texts(of: &[Allowed]) -> Vec<&str> {
    of.iter().map(|once| once.command().text()).collect()
}

/// The user says no.
fn no(requests: &AccessRequests, who: &Who, id: &str) -> bool {
    let keep = || Ok::<(), ()>(());
    requests.answered(who, id, Given::default(), keep).unwrap()
}

/// Asks, and gets a yes with news and a command allowed once.
fn asks_and_gets(requests: &AccessRequests, who: &Who) {
    assert!(requests.ask(who, Call::access("generate"), LIMITS));
    let id = requests.waiting()[0].1.id.clone();
    let keep = || Ok::<(), ()>(());
    assert_eq!(requests.answered(who, &id, given(), keep), Ok(true));
}

fn given() -> Given {
    Given {
        news: Some("news".to_owned()),
        once: Some(command("typos docs")),
    }
}

/// What the answer allows belongs to the request: without it, nothing is
/// kept, and when it can't be kept, the request waits on.
#[test]
fn an_answer_is_whole_or_nothing() {
    let requests = AccessRequests::default();
    let one = who("claude-1");
    assert!(requests.ask(&one, Call::access("generate"), LIMITS));
    let id = requests.waiting()[0].1.id.clone();
    let never = || -> Result<(), ()> { panic!("kept without a request") };
    assert_eq!(
        requests.answered(&one, "request-9", given(), never),
        Ok(false)
    );
    let full = || Err("full");
    assert_eq!(requests.answered(&one, &id, given(), full), Err("full"));
    assert_eq!(requests.waiting().len(), 1);
    assert_eq!(requests.once(&one).len(), 0);
    assert_eq!(requests.turn_starts(&one), None);
}

#[test]
fn an_agent_can_only_fill_its_own_places() {
    let requests = AccessRequests::default();
    let (one, two) = (who("claude-1"), who("claude-2"));
    assert!(requests.ask(&one, Call::access("generate"), LIMITS));
    assert!(
        !requests.ask(&one, Call::access("generate"), LIMITS),
        "the same"
    );
    assert!(
        !requests.ask(&one, Call::access("deploy"), LIMITS),
        "one waits"
    );
    assert!(requests.ask(&two, Call::access("generate"), LIMITS));
    let waiting = requests.waiting();
    assert_eq!(waiting.len(), 2);

    assert!(!no(&requests, &two, &waiting[0].1.id), "not its own");
    assert!(no(&requests, &one, &waiting[0].1.id));
    assert!(!no(&requests, &one, &waiting[0].1.id), "only once");
    assert!(requests.ask(&one, Call::access("deploy"), LIMITS));
    let id = requests.waiting()[0].1.id.clone();
    assert_ne!(id, waiting[0].1.id, "an id is not given twice");
    assert!(no(&requests, &one, &id));
    assert!(
        !requests.ask(&one, Call::access("more"), LIMITS),
        "two each turn"
    );
    let _ = requests.turn_starts(&one);
    assert!(requests.ask(&one, Call::access("more"), LIMITS));
}

#[test]
fn a_command_allowed_once_ends_with_the_turn_that_knew_of_it() {
    let requests = AccessRequests::default();
    let (one, two) = (who("claude-1"), who("claude-2"));
    asks_and_gets(&requests, &one);
    assert_eq!(requests.once(&two).len(), 0);
    assert_eq!(requests.turn_starts(&one).as_deref(), Some("news"));
    assert_eq!(texts(&requests.once(&one)), ["typos docs"]);
    assert_eq!(requests.turn_starts(&one), None, "told once");
    assert_eq!(requests.once(&one).len(), 0);
}

#[test]
fn a_command_allowed_once_is_used_up() {
    let requests = AccessRequests::default();
    let one = who("claude-1");
    requests.allow_once(&one, command("typos docs"));
    requests.allow_once(&one, command("typos docs"));
    assert!(requests.use_once(&who("claude-2"), "typos docs").is_none());
    assert!(requests.use_once(&one, "typos").is_none());
    assert!(requests.use_once(&one, "typos docs").is_some());
    assert!(requests.use_once(&one, "typos docs").is_none());
}

/// A new agent may get the id of one that is gone.
#[test]
fn nothing_is_left_for_the_next_agent_of_the_same_id() {
    let requests = AccessRequests::default();
    let one = who("claude-1");
    asks_and_gets(&requests, &one);
    assert!(requests.ask(&one, Call::access("deploy"), LIMITS));
    assert!(requests.forget(&one.root, &one.agent));
    assert_eq!(requests.waiting().len(), 0);
    assert_eq!(requests.once(&one).len(), 0);
    assert_eq!(requests.turn_starts(&one), None);
    assert!(!requests.forget(&one.root, &one.agent));
}
