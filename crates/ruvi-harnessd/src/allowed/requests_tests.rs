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

    assert!(!requests.answered(&two, &waiting[0].1.id), "not its own");
    assert!(requests.answered(&one, &waiting[0].1.id));
    assert!(!requests.answered(&one, &waiting[0].1.id), "only once");
    assert!(requests.ask(&one, Call::access("deploy"), LIMITS));
    let id = requests.waiting()[0].1.id.clone();
    assert_ne!(id, waiting[0].1.id, "an id is not given twice");
    let _ = requests.answered(&one, &id);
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
    requests.allow_once(&one, command("typos docs"));
    requests.tell(&one, "news".to_owned());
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
    let _ = requests.ask(&one, Call::access("generate"), LIMITS);
    requests.allow_once(&one, command("typos docs"));
    requests.tell(&one, "news".to_owned());
    assert!(requests.forget(&one.root, &one.agent));
    assert_eq!(requests.waiting().len(), 0);
    assert_eq!(requests.once(&one).len(), 0);
    assert_eq!(requests.turn_starts(&one), None);
    assert!(!requests.forget(&one.root, &one.agent));
}
