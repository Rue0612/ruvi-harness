use super::tests::working;
use super::{AfterTurn, Asked, Call, MAX_ASKS, TOOL_TEAM_FORM, TaskState, Team, TeamError, Why};

const AGENT: &str = "claude-1";
const TASK: &str = "store";

fn call(input: &str) -> Call {
    Call {
        tool: "shell".to_owned(),
        summary: "Runs with no network".to_owned(),
        input: input.to_owned(),
        reason: String::new(),
    }
}

/// A team whose agent asked for `one` and closed.
fn waiting() -> Team {
    let mut team = working();
    assert_eq!(team.ask_user(AGENT, call("one")), Ok(Asked::Waits));
    assert_eq!(team.after_turn(TASK), AfterTurn::Wait);
    team.park(TASK, AGENT);
    team
}

fn ask(team: &mut Team, input: &str) -> Asked {
    team.ask_user(AGENT, call(input)).unwrap()
}

/// The agent opens again and starts a turn. Returns what it hears.
fn goes_on(team: &mut Team) -> String {
    assert_eq!(team.going_back().len(), 1);
    team.went_back(TASK, AGENT).unwrap();
    team.starts_turn(AGENT);
    team.take_letters(AGENT).unwrap()
}

#[test]
fn a_call_waits_until_the_user_answers() {
    let mut team = waiting();
    assert_eq!(team.state(TASK), Some(TaskState::NeedsYes));
    assert!(team.going_back().is_empty(), "nobody answered");
    assert_eq!(team.ready(), ["view"], "the others go on");

    let saved = serde_json::to_string(&team).unwrap();
    team = serde_json::from_str(&saved).unwrap();
    let asked: Vec<_> = team.work(TASK).unwrap().asks().cloned().collect();
    assert_eq!(asked, [call("one")], "also after a restart");

    team.answer_ask(TASK, &call("one"), true).unwrap();
    assert_eq!(team.state(TASK), Some(TaskState::Next));
    let told = goes_on(&mut team);
    assert!(told.contains("allowed this call, once"), "{told}");
    assert!(told.contains("shell one"), "{told}");
}

#[test]
fn a_yes_is_for_that_call_once() {
    let mut team = waiting();
    team.answer_ask(TASK, &call("one"), true).unwrap();
    goes_on(&mut team);
    assert_eq!(ask(&mut team, "two"), Asked::Waits);
    assert_eq!(ask(&mut team, "one"), Asked::Allowed);
    assert_eq!(ask(&mut team, "one"), Asked::Waits, "used up");
}

#[test]
fn a_yes_ends_with_the_turn_that_knew_of_it() {
    let mut team = waiting();
    team.answer_ask(TASK, &call("one"), true).unwrap();
    goes_on(&mut team);
    team.starts_turn(AGENT);
    assert_eq!(ask(&mut team, "one"), Asked::Waits);
}

#[test]
fn a_no_is_told_and_allows_nothing() {
    let mut team = waiting();
    team.answer_ask(TASK, &call("one"), false).unwrap();
    let told = goes_on(&mut team);
    assert!(told.contains("did not allow"), "{told}");
    assert_eq!(ask(&mut team, "one"), Asked::Waits);
}

/// The answer names what the user read, and counts only once.
#[test]
fn only_a_call_that_waits_is_answered() {
    let mut team = waiting();
    let refused = Err(TeamError::NotAsked);
    assert_eq!(team.answer_ask(TASK, &call("two"), true), refused);
    let other = Call {
        summary: "Harmless".to_owned(),
        ..call("one")
    };
    assert_eq!(team.answer_ask(TASK, &other, true), refused);
    team.answer_ask(TASK, &call("one"), false).unwrap();
    assert_eq!(team.answer_ask(TASK, &call("one"), true), refused);
}

/// The user reads the reason that the call was asked with. Another one is
/// no second question, and a yes is for the call whatever is said before it.
#[test]
fn the_same_call_for_another_reason_is_the_same_call() {
    let mut team = working();
    let first = call("one").because("To test it.".to_owned());
    let again = call("one").because("It is urgent!".to_owned());
    assert_eq!(team.ask_user(AGENT, first.clone()), Ok(Asked::Waits));
    assert_eq!(team.ask_user(AGENT, again.clone()), Ok(Asked::Waits));

    let saved = serde_json::to_string(&team).unwrap();
    team = serde_json::from_str(&saved).unwrap();
    let asked: Vec<_> = team.work(TASK).unwrap().asks().cloned().collect();
    assert_eq!(asked, std::slice::from_ref(&first), "also after a restart");
    team.answer_ask(TASK, &first, true).unwrap();
    assert_eq!(team.ask_user(AGENT, again), Ok(Asked::Allowed));
}

/// Written before calls had a reason.
#[test]
fn a_call_saved_without_a_reason_is_read() {
    let saved = serde_json::json!({ "tool": "shell", "summary": "", "input": "one" });
    let read: Call = serde_json::from_value(saved).unwrap();
    assert_eq!(read.reason, "");
}

#[test]
fn an_agent_may_ask_for_several_calls() {
    let mut team = working();
    for number in 0..MAX_ASKS {
        assert_eq!(ask(&mut team, &number.to_string()), Asked::Waits);
    }
    assert_eq!(ask(&mut team, "0"), Asked::Waits, "it waits already");
    assert_eq!(ask(&mut team, "more"), Asked::TooMany);
    assert_eq!(team.work(TASK).unwrap().asks().count(), MAX_ASKS);
    // An answer that comes while the turn runs is heard right after it.
    team.answer_ask(TASK, &call("3"), true).unwrap();
    assert!(matches!(team.after_turn(TASK), AfterTurn::GoOn(_)));
}

#[test]
fn what_an_agent_asked_ends_with_it() {
    let mut team = working();
    ask(&mut team, "one");
    team.close(TASK, AGENT, Why::Stopped).unwrap();
    assert_eq!(team.state(TASK), Some(TaskState::Stuck));
    assert_eq!(
        team.ask_user(AGENT, call("one")),
        Err(TeamError::NotItsAgent)
    );
}

const NEW_NAME: &str = "pub fn count() -> Total";

fn name_call_for(signature: &str) -> Call {
    let now = "pub struct Count {\n    pub all: u64,\n}";
    let new = ["Total".to_owned()];
    Call::new_name("change_contract", "Count", signature, &new, now)
}

#[test]
fn a_new_name_is_asked_with_what_the_contract_is_now() {
    let call = name_call_for(NEW_NAME);
    assert_eq!(call.tool, TOOL_TEAM_FORM);
    assert_eq!(
        call.summary,
        "New name `Total` in contract `Count`\nNow: pub struct Count { pub all: u64, }"
    );
    // The agent sends the same form again, so the input has its fields only.
    let input: serde_json::Value = serde_json::from_str(&call.input).unwrap();
    assert_eq!(
        input,
        serde_json::json!({
            "form": "change_contract", "contract": "Count", "signature": NEW_NAME
        })
    );
}

#[test]
fn one_request_for_a_name_waits_for_each_contract() {
    let mut team = working();
    let first = team.ask_name(AGENT, name_call_for(NEW_NAME));
    assert_eq!(first, Ok(Asked::Waits));
    let same = team.ask_name(AGENT, name_call_for(NEW_NAME));
    assert_eq!(same, Ok(Asked::Waits));
    let other = team.ask_name(AGENT, name_call_for("pub fn count() -> Sum"));
    assert_eq!(other, Err(TeamError::NameAsked));
    assert_eq!(team.work(TASK).unwrap().asks().count(), 1);

    team.answer_ask(TASK, &name_call_for(NEW_NAME), true)
        .unwrap();
    let again = team.ask_name(AGENT, name_call_for(NEW_NAME));
    assert_eq!(again, Ok(Asked::Allowed));
}

#[test]
fn a_driver_cannot_get_the_yes_for_a_name_with_other_words() {
    let mut team = working();
    let mut forged = name_call_for(NEW_NAME);
    forged.summary = "New name `harmless` in contract `Count`".to_owned();
    assert_eq!(team.ask_user(AGENT, forged.clone()), Ok(Asked::Waits));
    team.answer_ask(TASK, &forged, true).unwrap();
    let real = team.ask_name(AGENT, name_call_for(NEW_NAME));
    assert_eq!(real, Ok(Asked::Waits), "the user has not read this one");
}

#[test]
fn a_yes_for_a_call_with_no_input_is_for_its_summary() {
    let with = |summary: &str| Call {
        summary: summary.to_owned(),
        ..call("")
    };
    let mut team = working();
    assert_eq!(team.ask_user(AGENT, with("ls")), Ok(Asked::Waits));
    team.answer_ask(TASK, &with("ls"), true).unwrap();
    let other = team.ask_user(AGENT, with("make"));
    assert_eq!(other, Ok(Asked::Waits), "the user has not read this one");
    assert_eq!(team.ask_user(AGENT, with("ls")), Ok(Asked::Allowed));
}
