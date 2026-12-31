use std::sync::Mutex;
use std::thread;

use super::*;

/// A plan for one agent: the second task waits for the first.
fn in_a_row() -> String {
    Plan::EXAMPLE.replace(
        "needs = [\"ChatTokens\"]",
        "needs = [\"ChatTokens\"]\nafter = [\"save-tokens\"]",
    )
}

/// A plan whose agents work already.
const RUNS: &str = "goal-9";

/// Drafts that take the id they replace, or are `goal-1`.
#[derive(Debug)]
struct Kept(Arc<Mutex<Vec<String>>>);

impl PlanDrafts for Kept {
    fn keep(&self, text: &str, plan: &Plan, replaces: Option<&str>) -> Result<Waiting, String> {
        assert_eq!(Ok(plan), Plan::from_toml(text).as_ref().map_err(|_| ()));
        self.0.lock().unwrap().push(text.to_owned());
        if replaces == Some(RUNS) {
            return Ok(Waiting::Fix("save-tokens".to_owned()));
        }
        Ok(Waiting::Draft(replaces.unwrap_or("goal-1").to_owned()))
    }

    fn text(&self, id: &str) -> Result<String, String> {
        Ok(format!("the text of {id}"))
    }
}

fn nowhere() -> Box<dyn PlanDrafts> {
    Box::new(Kept(Arc::default()))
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
    let tool = TeamProposals::new(Arc::clone(&turn_mode), Arc::clone(&asks), nowhere());
    let (open, incoming) = asks.open();
    thread::scope(|scope| {
        let user = scope.spawn(|| {
            let mut asked = Vec::new();
            incoming.answer_with(
                |question| {
                    asked.push(question.clone());
                    choice
                },
                |_| {},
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
    let tool = TeamProposals::new(Arc::default(), Arc::default(), nowhere());
    for arguments in [json!({}), json!({ "plan": null }), Value::Null] {
        let told = tool.propose(&arguments).unwrap();
        assert!(told.contains(Plan::EXAMPLE) && told.contains("`owns`"));
    }
    assert!(tool.propose(&json!({ "plan": 3 })).is_err());
    let read = tool.propose(&json!({ "draft": "goal-2" }));
    assert_eq!(read.as_deref(), Ok("the text of goal-2"));
}

#[test]
fn a_plan_for_one_agent_asks_the_user() {
    use ExecutionMode::{Build, Plan};
    for (mode, choice, expected) in [
        (Build, Some(TeamChoice::OneAgent), ALONE),
        (Plan, Some(TeamChoice::OneAgent), ALONE_LATER),
        (Build, Some(TeamChoice::Team), &waits("goal-1")),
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
    assert_eq!((answer, asked), (Ok(waits("goal-1")), Vec::new()));
}

fn waits(id: &str) -> String {
    format!("The plan `{id}` {WAITS}")
}

#[test]
fn only_a_plan_that_passed_waits_for_the_user() {
    let kept = Arc::<Mutex<Vec<String>>>::default();
    let drafts = Box::new(Kept(Arc::clone(&kept)));
    let tool = TeamProposals::new(Arc::default(), Arc::default(), drafts);
    let bad = Plan::EXAMPLE.replace("small", "tiny");
    tool.propose(&json!({ "plan": bad })).unwrap_err();
    assert!(kept.lock().unwrap().is_empty());
    // The next text of a draft asks nothing, even when one agent is enough.
    let next = json!({ "plan": in_a_row(), "draft": "goal-3" });
    assert_eq!(tool.propose(&next), Ok(waits("goal-3")));
    assert_eq!(*kept.lock().unwrap(), [in_a_row()]);
    let odd = json!({ "plan": in_a_row(), "draft": 3 });
    tool.propose(&odd).unwrap_err();
}

#[test]
fn another_text_of_a_stuck_task_waits_too() {
    let tool = TeamProposals::new(Arc::default(), Arc::default(), nowhere());
    let next = json!({ "plan": in_a_row(), "draft": RUNS });
    let told = tool.propose(&next).unwrap();
    assert_eq!(told, format!("The task `save-tokens` {FIX_WAITS}"));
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
