use std::thread;

use super::*;
use crate::backend::permission::PermissionDecision;

/// A plan for one agent: the second task waits for the first.
fn in_a_row() -> String {
    Plan::EXAMPLE.replace(
        "needs = [\"ChatTokens\"]",
        "needs = [\"ChatTokens\"]\nafter = [\"save-tokens\"]",
    )
}

/// Proposes `plan` in a turn of `mode` whose user picks `choice`. Returns
/// the tool's answer and what the user was asked.
fn propose(
    plan: &str,
    mode: ExecutionMode,
    choice: Option<TeamChoice>,
) -> (Result<String, String>, Vec<TeamQuestion>) {
    let (turn_mode, asks) = (Arc::new(TurnMode::default()), Arc::new(TurnAsks::default()));
    let _mode = turn_mode.for_turn(mode);
    let tool = TeamProposals::new(Arc::clone(&turn_mode), Arc::clone(&asks));
    let (open, incoming) = asks.open();
    thread::scope(|scope| {
        let user = scope.spawn(|| {
            let mut asked = Vec::new();
            incoming.answer_with(
                |_| PermissionDecision::Deny,
                |question| {
                    asked.push(question.clone());
                    choice
                },
            );
            asked
        });
        let answer = tool.propose(&json!({ "plan": plan }));
        drop(open);
        (answer, user.join().unwrap())
    })
}

#[test]
fn a_call_without_a_plan_explains_the_format() {
    let tool = TeamProposals::new(Arc::default(), Arc::default());
    for arguments in [json!({}), json!({ "plan": null }), Value::Null] {
        let told = tool.propose(&arguments).unwrap();
        assert!(told.contains(Plan::EXAMPLE) && told.contains("`owns`"));
    }
    assert!(tool.propose(&json!({ "plan": 3 })).is_err());
}

#[test]
fn a_plan_for_one_agent_asks_the_user() {
    use ExecutionMode::{Build, Plan};
    for (mode, choice, expected) in [
        (Build, Some(TeamChoice::OneAgent), ALONE),
        (Plan, Some(TeamChoice::OneAgent), ALONE_LATER),
        (Build, Some(TeamChoice::Team), NOT_YET),
        (Build, None, NO_ANSWER),
    ] {
        let (answer, asked) = propose(&in_a_row(), mode, choice);
        assert_eq!(answer.as_deref(), Ok(expected));
        let expected = TeamQuestion {
            goal: "The list of saved chats shows how many tokens each chat used".to_owned(),
            tasks: 2,
            at_once: 1,
            speedup_percent: 100,
        };
        assert_eq!(asked, [expected]);
    }
}

#[test]
fn a_plan_for_a_team_asks_nothing() {
    let (answer, asked) = propose(Plan::EXAMPLE, ExecutionMode::Build, None);
    assert_eq!((answer.as_deref(), asked), (Ok(NOT_YET), Vec::new()));
}

#[test]
fn a_bad_plan_gets_its_problems_and_asks_nothing() {
    let circle = Plan::EXAMPLE.replace(
        "provides = [\"ChatTokens\"]",
        "provides = [\"ChatTokens\"]\nafter = [\"show-tokens\"]",
    );
    let overlap = Plan::EXAMPLE.replace(
        "\"crates/ruvi-harness/src/chats_view.rs\"",
        "\"crates/ruvi-harnessd/src/supervisor_chats.rs\"",
    );
    for (plan, told) in [(circle, "wait for each other"), (overlap, "both own")] {
        let (answer, asked) = propose(&plan, ExecutionMode::Plan, Some(TeamChoice::Team));
        let problem = answer.unwrap_err();
        assert!(problem.contains(told), "{problem}");
        assert_eq!(asked, []);
    }
}

#[test]
fn invisible_characters_show() {
    let plan = in_a_row().replace("The list of saved", "The\u{200b} \u{202e}list of saved");
    let (_, asked) = propose(&plan, ExecutionMode::Plan, None);
    let goal = &asked[0].goal;
    assert!(goal.starts_with("The\\u200b \\u202elist of"), "{goal}");
    // The parser quotes the plan's own line in its error.
    let (answer, _) = propose("goal = \u{202e}x", ExecutionMode::Plan, None);
    let problem = answer.unwrap_err();
    assert!(problem.contains("\\u202e") && !problem.contains('\u{202e}'));
}

#[test]
fn only_a_known_choice_is_one() {
    for choice in TeamChoice::ALL {
        assert_eq!(
            TeamChoice::read(&json!({ CHOICE: choice.id() })),
            Some(choice)
        );
    }
    for bad in [
        json!({}),
        json!({ CHOICE: null }),
        json!({ CHOICE: "yes" }),
        json!(true),
    ] {
        assert_eq!(TeamChoice::read(&bad), None);
    }
}
