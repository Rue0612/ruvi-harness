use super::{AfterFailure, Failure, GoalState, TaskState, Team, TeamError, Why};
use crate::plan::{Plan, Problem};

/// `store` and `view` start at once; `docs` waits for both.
fn plan() -> Plan {
    let task = |id: &str, after: &str| {
        format!(
            r#"
[[task]]
id = "{id}"
goal = "Do {id}"
size = "medium"
owns = ["src/{id}.rs"]
after = [{after}]
[task.test]
file = "tests/{id}.rs"
name = "{id}_works"
code = "fn {id}_works() {{}}"
"#
        )
    };
    let text = [
        "goal = \"Show the tokens\"".to_owned(),
        task("store", ""),
        task("view", ""),
        task("docs", r#""store", "view""#),
    ];
    Plan::from_toml(&text.concat()).unwrap()
}

pub(super) fn team() -> Team {
    Team::new(plan()).unwrap()
}

/// A team whose `store` is with `claude-1`.
pub(super) fn working() -> Team {
    let mut team = team();
    team.start("store", "claude-1").unwrap();
    team
}

pub(super) fn failure(message: &str) -> Failure {
    Failure {
        message: message.to_owned(),
        at: None,
    }
}

fn finish(team: &mut Team, task: &str, agent: &str) {
    team.start(task, agent).unwrap();
    team.passed(task, agent).unwrap();
    team.accept(task).unwrap();
}

#[test]
fn a_plan_with_problems_makes_no_team() {
    let mut plan = plan();
    plan.tasks[0].owns.clear();
    let problems = Team::new(plan).unwrap_err();
    assert_eq!(problems, [Problem::OwnsNothing("store".to_owned())]);
}

#[test]
fn a_task_waits_until_all_those_before_it_are_accepted() {
    let mut team = team();
    assert_eq!(team.ready(), ["store", "view"]);
    assert_eq!(team.state("docs"), Some(TaskState::Waiting));

    finish(&mut team, "store", "claude-1");
    team.start("view", "claude-2").unwrap();
    team.passed("view", "claude-2").unwrap();
    assert_eq!(team.ready(), [""; 0], "`view` still needs its review");

    team.accept("view").unwrap();
    assert_eq!(team.ready(), ["docs"]);
}

#[test]
fn a_task_that_is_not_ready_cannot_start() {
    let mut team = working();
    assert_eq!(team.start("docs", "claude-2"), Err(TeamError::NotReady));
    assert_eq!(team.start("store", "claude-2"), Err(TeamError::NotReady));
    assert_eq!(team.start("other", "claude-2"), Err(TeamError::Unknown));
}

#[test]
fn the_third_failure_of_one_kind_gives_the_task_to_a_new_agent() {
    let mut team = working();
    let mut fail = |message| team.failed("store", "claude-1", failure(message)).unwrap();
    assert_eq!(fail("left: 0"), AfterFailure::TryAgain);
    assert_eq!(fail("left: 0"), AfterFailure::TryAgain);
    assert_eq!(fail("left: 0"), AfterFailure::NewAgent);
    assert_eq!(team.state("store"), Some(TaskState::Next));

    let work = team.work("store").unwrap();
    assert_eq!(work.agent(), None);
    assert_eq!(work.closed()[0].agent, "claude-1");
    assert_eq!(work.closed()[0].why, Why::SameFailure(failure("left: 0")));
}

#[test]
fn a_moved_line_does_not_make_a_failure_another_one() {
    let mut team = working();
    let at = |line: &str| Failure {
        message: "left: 0".to_owned(),
        at: Some(format!("src/store.rs:{line}")),
    };
    team.failed("store", "claude-1", at("3")).unwrap();
    team.failed("store", "claude-1", at("9")).unwrap();
    let last = team.failed("store", "claude-1", at("12"));
    assert_eq!(last, Ok(AfterFailure::NewAgent));
}

#[test]
fn different_failures_count_as_tries_but_close_nobody() {
    let mut team = working();
    for n in 0..10 {
        let after = team.failed("store", "claude-1", failure(&n.to_string()));
        assert_eq!(after, Ok(AfterFailure::TryAgain));
    }
    assert_eq!(team.work("store").unwrap().tries(), 10);
}

#[test]
fn failures_in_turns_still_close_the_agent() {
    let mut team = working();
    let afters: Vec<_> = ["a", "b", "a", "b", "a"]
        .map(|m| team.failed("store", "claude-1", failure(m)).unwrap())
        .into();
    assert_eq!(afters.last(), Some(&AfterFailure::NewAgent));
}

#[test]
fn a_task_that_two_agents_left_waits_for_the_user() {
    let mut team = working();
    let first = team.close("store", "claude-1", Why::Limit);
    assert_eq!(first, Ok(AfterFailure::NewAgent));
    team.start("store", "claude-3").unwrap();
    let second = team.close("store", "claude-3", Why::Ended);
    assert_eq!(second, Ok(AfterFailure::Stuck));
    assert_eq!(team.state("store"), Some(TaskState::Stuck));
    assert_eq!(team.ready(), ["view"], "the others go on");

    team.retry("store").unwrap();
    assert_eq!(team.state("store"), Some(TaskState::Next));
    team.start("store", "claude-4").unwrap();
    assert_eq!(
        team.close("store", "claude-4", Why::Limit),
        Ok(AfterFailure::Stuck),
        "each yes gives one more agent"
    );
    assert_eq!(team.work("store").unwrap().closed().len(), 3);
}

#[test]
fn the_failures_of_every_agent_count_until_the_user_sends_one() {
    let mut team = working();
    for agent in ["claude-1", "claude-2"] {
        if agent == "claude-2" {
            team.start("store", agent).unwrap();
        }
        for _ in 0..3 {
            team.failed("store", agent, failure("same")).unwrap();
        }
    }
    assert_eq!(team.work("store").unwrap().failed(), 6);
    team.retry("store").unwrap();
    assert_eq!(team.work("store").unwrap().failed(), 0);
}

#[test]
fn a_new_agent_starts_with_no_tries() {
    let mut team = working();
    team.failed("store", "claude-1", failure("a")).unwrap();
    team.close("store", "claude-1", Why::Limit).unwrap();
    team.start("store", "claude-2").unwrap();
    assert_eq!(team.work("store").unwrap().tries(), 0);
}

#[test]
fn news_of_an_agent_that_has_not_the_task_changes_nothing() {
    let mut team = working();
    team.close("store", "claude-1", Why::Limit).unwrap();
    team.start("store", "claude-2").unwrap();
    let late = team.failed("store", "claude-1", failure("a"));
    assert_eq!(late, Err(TeamError::NotItsAgent));
    assert_eq!(
        team.passed("store", "claude-1"),
        Err(TeamError::NotItsAgent)
    );
    assert_eq!(team.state("store"), Some(TaskState::Working));
}

#[test]
fn only_a_task_that_passed_can_be_accepted() {
    let mut team = working();
    assert_eq!(team.accept("store"), Err(TeamError::NotInReview));
    team.passed("store", "claude-1").unwrap();
    assert_eq!(team.state("store"), Some(TaskState::NeedsReview));
    team.accept("store").unwrap();
    assert_eq!(team.state("store"), Some(TaskState::Done));
    assert_eq!(team.work("store").unwrap().done_by(), Some("claude-1"));
}

#[test]
fn the_same_agent_comes_back_to_answer_the_review() {
    let mut team = working();
    team.failed("store", "claude-1", failure("a")).unwrap();
    team.passed("store", "claude-1").unwrap();
    assert_eq!(team.answer_review("store"), Ok("claude-1"));
    assert_eq!(team.state("store"), Some(TaskState::Working));
    assert_eq!(team.work("store").unwrap().tries(), 0);
    assert_eq!(team.answer_review("view"), Err(TeamError::NotInReview));
}

#[test]
fn a_paused_team_opens_nobody_and_goes_on_later() {
    let mut team = working();
    team.pause("the provider has no quota left");
    assert_eq!(team.ready(), [""; 0]);
    assert_eq!(team.start("view", "claude-2"), Err(TeamError::NotReady));
    assert_eq!(team.goal_state(), GoalState::Paused);
    assert_eq!(team.paused(), Some("the provider has no quota left"));
    assert_eq!(team.state("view"), Some(TaskState::Paused));
    assert_eq!(team.state("store"), Some(TaskState::Working));

    team.go_on();
    assert_eq!(team.ready(), ["view"]);
    assert_eq!(team.goal_state(), GoalState::Running);
}

#[test]
fn nobody_takes_over_from_an_agent_that_was_stopped() {
    for why in [Why::Stopped, Why::Unsafe] {
        let mut team = working();
        let after = team.close("store", "claude-1", why);
        assert_eq!(after, Ok(AfterFailure::Stuck), "the user decides");
    }
}

#[test]
fn the_goal_is_done_when_every_task_is_accepted() {
    let mut team = team();
    assert_eq!(team.goal_state(), GoalState::Waiting);
    for (task, agent) in [("store", "a-1"), ("view", "a-2"), ("docs", "a-3")] {
        assert_ne!(team.goal_state(), GoalState::Done);
        finish(&mut team, task, agent);
    }
    assert_eq!(team.goal_state(), GoalState::Done);
}

#[test]
fn tokens_of_closed_agents_still_count() {
    let mut team = working();
    team.spent("store", 100);
    team.close("store", "claude-1", Why::Limit).unwrap();
    team.start("store", "claude-2").unwrap();
    team.spent("store", 20);
    team.spent("view", 3);
    assert_eq!(team.work("store").unwrap().tokens(), 120);
    assert_eq!(team.tokens(), 123);
}

#[test]
fn a_judging_test_is_told_only_while_its_work_waits_for_the_user() {
    let mut team = team();
    team.start("store", "a-1").unwrap();
    assert_eq!(team.judged_by("a-1"), None);
    team.passed("store", "a-1").unwrap();
    let test = team.judged_by("a-1").unwrap();
    assert_eq!(test, &team.plan().task("store").unwrap().test);
    assert_eq!(team.judged_by("a-2"), None);
    team.answer_review("store").unwrap();
    assert_eq!(team.judged_by("a-1"), None);
    team.passed("store", "a-1").unwrap();
    team.accept("store").unwrap();
    assert_eq!(team.judged_by("a-1"), None);
}
