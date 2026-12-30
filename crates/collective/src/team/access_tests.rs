use super::tests::working;
use super::{AccessLimits, AfterTurn, Asked, Call, TaskState, Team, TeamError};

const AGENT: &str = "claude-1";
const TASK: &str = "store";
const LIMITS: AccessLimits = AccessLimits {
    waiting: 1,
    each_task: 3,
};

fn asks(team: &mut Team, why: &str) -> bool {
    team.request_access(AGENT, Call::access(why), LIMITS)
        .unwrap()
}

/// What the agent hears once it opens again.
fn goes_on(team: &mut Team) -> Option<String> {
    assert_eq!(team.going_back().len(), 1);
    team.went_back(TASK, AGENT).unwrap();
    team.starts_turn(AGENT);
    team.take_letters(AGENT)
}

#[test]
fn a_request_waits_for_the_user_and_a_yes_is_told() {
    let mut team = working();
    assert!(asks(&mut team, "make the parser"));
    assert_eq!(team.state(TASK), Some(TaskState::NeedsYes));
    assert_eq!(team.after_turn(TASK), AfterTurn::Wait);
    team.park(TASK, AGENT);
    assert!(team.going_back().is_empty(), "nobody answered");

    let saved = serde_json::to_string(&team).unwrap();
    team = serde_json::from_str(&saved).unwrap();
    let call = Call::access("make the parser");
    let asked: Vec<_> = team.work(TASK).unwrap().asks().cloned().collect();
    assert_eq!(asked, std::slice::from_ref(&call), "also after a restart");

    let news = Some("run it".to_owned());
    team.answer_access(TASK, &call, news).unwrap();
    assert_eq!(goes_on(&mut team).as_deref(), Some("run it"));
}

/// The agent goes on with what it has, and nothing says that it was a no.
#[test]
fn a_no_is_never_told() {
    let mut team = working();
    asks(&mut team, "make the parser");
    team.park(TASK, AGENT);
    let call = Call::access("make the parser");
    team.answer_access(TASK, &call, None).unwrap();
    assert_eq!(goes_on(&mut team), None);
    let again = team.answer_access(TASK, &call, None);
    assert_eq!(again, Err(TeamError::NotAsked));
}

#[test]
fn only_a_few_requests_reach_the_user() {
    let mut team = working();
    assert!(asks(&mut team, "one"));
    assert!(!asks(&mut team, "two"), "one waits already");
    for why in ["one", "two"] {
        team.answer_access(TASK, &Call::access(why), None).unwrap();
        assert!(asks(&mut team, if why == "one" { "two" } else { "three" }));
    }
    team.answer_access(TASK, &Call::access("three"), None)
        .unwrap();
    assert!(!asks(&mut team, "four"), "three for each task");
    let saved = serde_json::to_string(&team).unwrap();
    team = serde_json::from_str(&saved).unwrap();
    assert!(!asks(&mut team, "four"), "also after a restart");
}

/// A command that stopped because its file changed fills the same places.
#[test]
fn a_changed_command_waits_like_a_request() {
    let mut team = working();
    let call = Call::changed("./gen.sh");
    assert_eq!(call.changed_command(), Some("./gen.sh"));
    assert_eq!(Call::access("./gen.sh").changed_command(), None);
    let ask = |team: &mut Team| team.request_access(AGENT, call.clone(), LIMITS);
    assert_eq!(ask(&mut team), Ok(true));
    assert_eq!(ask(&mut team), Ok(false), "the same");
    assert!(!asks(&mut team, "more"));
    let words = team.answer_access(TASK, &Call::access("./gen.sh"), None);
    assert_eq!(words, Err(TeamError::NotAsked));
    team.answer_access(TASK, &call, None).unwrap();
    assert!(asks(&mut team, "more"));
}

/// A driver can't make a request look like a call, or a call like a request:
/// only the user's own command answers one.
#[test]
fn a_yes_alone_gives_no_access() {
    let mut team = working();
    let call = Call::access("make the parser");
    assert_eq!(team.ask_user(AGENT, call.clone()), Ok(Asked::TooMany));
    asks(&mut team, "make the parser");
    let yes = team.answer_ask(TASK, &call, true);
    assert_eq!(yes, Err(TeamError::NotAsked));
    assert_eq!(team.work(TASK).unwrap().asks().count(), 1, "it still waits");
    let other = Call {
        tool: "shell".to_owned(),
        ..call
    };
    team.ask_user(AGENT, other.clone()).unwrap();
    let news = Some("run it".to_owned());
    let access = team.answer_access(TASK, &other, news);
    assert_eq!(access, Err(TeamError::NotAsked));
}
