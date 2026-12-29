use super::{Closed, Code, Failure, TaskState, Team, Together, Why};
use crate::plan::Plan;

const PLAN: &str = r#"
goal = "Show tokens"

[[contract]]
name = "Count"
item = "src/count.rs::count"
signature = "pub fn count() -> u64"

[[contract]]
name = "Show"
item = "src/show.rs::show"
signature = "pub fn show() -> String"
"#;

/// `write` provides Count, `show` uses it and provides Show, `page` uses that.
fn plan() -> Plan {
    let task = |id: &str, provides: &str, needs: &str| {
        format!(
            "[[task]]\nid = \"{id}\"\ngoal = \"g\"\nsize = \"small\"\nowns = [\"src/{id}.rs\"]\n\
             provides = [{provides}]\nneeds = [{needs}]\n[task.test]\nfile = \"tests/{id}.rs\"\n\
             name = \"{id}_works\"\ncode = \"fn {id}_works() {{ secret_code }}\"\n"
        )
    };
    let tasks = [
        task("page", "", "\"Show\""),
        task("show", "\"Show\"", "\"Count\""),
        task("count", "\"Count\"", ""),
    ];
    Plan::from_toml(&format!("{PLAN}{}", tasks.concat())).unwrap()
}

fn code(task: &str, team: &Team) -> Code {
    Code {
        head: "head".to_owned(),
        base: format!("{task}-base"),
        tip: None,
        with: team.unfinished_providers(task),
    }
}

/// Starts `task` and has it pass alone, at commit `tip`.
fn pass(team: &mut Team, task: &str, tip: &str) {
    let agent = format!("{task}-1");
    if team.start(task, &agent).is_ok() {
        let code = code(task, team);
        team.started_from(task, &agent, code).unwrap();
    }
    team.is_at(task, &agent, tip).unwrap();
    team.passed(task, &agent).unwrap();
}

fn states(team: &Team) -> [TaskState; 3] {
    ["page", "show", "count"].map(|task| team.state(task).unwrap())
}

pub(super) fn failure() -> Failure {
    Failure {
        message: "it panics".to_owned(),
        at: Some("tests/show.rs:3".to_owned()),
    }
}

/// `show` and `count` passed alone.
pub(super) fn two_passed() -> (Team, Together) {
    let mut team = Team::new(plan()).unwrap();
    pass(&mut team, "show", "s1");
    assert_eq!(team.state("show"), Some(TaskState::Joining));
    assert_eq!(team.to_test_together(), None, "count did not pass yet");
    pass(&mut team, "count", "c1");
    let tested = team.to_test_together().unwrap();
    (team, tested)
}

#[test]
fn a_task_is_reviewed_after_it_passed_with_what_it_uses() {
    let (mut team, tested) = two_passed();
    let tips: Vec<_> = tested.works.iter().map(|w| w.tip.as_deref()).collect();
    assert_eq!(tips, [Some("c1"), Some("s1")], "who writes goes first");
    pass(&mut team, "page", "p1");
    assert_eq!(team.to_test_together().unwrap().task, "show");
    team.passed_together(&tested);
    assert_eq!(
        states(&team),
        [
            TaskState::Joining,
            TaskState::NeedsReview,
            TaskState::NeedsReview
        ]
    );
    let page = team.to_test_together().unwrap();
    assert_eq!((page.task.as_str(), page.works.len()), ("page", 3));
    team.accept("page").unwrap_err();
    team.pause("x");
    assert_eq!(team.to_test_together(), None);
}

#[test]
fn a_reviewed_task_comes_with_the_works_it_uses() {
    let (mut team, tested) = two_passed();
    let tasks = |team: &Team| -> Vec<_> { team.reviewed().into_iter().map(|t| t.task).collect() };
    assert_eq!(tasks(&team), ["count"], "`show` is not tested with it yet");
    team.passed_together(&tested);
    assert_eq!(tasks(&team), ["show", "count"]);
    assert_eq!(team.reviewed()[0], tested);
    team.accept("count").unwrap();
    assert_eq!(tasks(&team), ["show"]);
}

#[test]
fn a_broken_contract_fails_both_sides() {
    let (mut team, tested) = two_passed();
    team.failed_together(&tested, failure());
    assert_eq!(states(&team)[1..], [TaskState::Next, TaskState::Next]);
    assert!(team.ready().iter().all(|task| *task == "page"));
    let [show, count] = team.going_back().try_into().unwrap();
    assert_eq!((show.task.as_str(), count.task.as_str()), ("show", "count"));
    for told in [&show.prompt, &count.prompt] {
        assert!(told.contains("`show_works`") && told.contains("tests/show.rs:3"));
        assert!(
            told.contains("`Count`") && !told.contains("secret_code"),
            "{told}"
        );
    }
    assert_eq!(team.work("show").unwrap().tries(), 1);
    assert_eq!(
        team.work("count").unwrap().tries(),
        0,
        "its own test passes"
    );
    team.went_back("show", "other").unwrap_err();
    team.went_back("show", "show-1").unwrap();
    team.went_back("count", "count-1").unwrap();
    pass(&mut team, "show", "s2");
    assert_eq!(team.to_test_together(), None);
    pass(&mut team, "count", "c2");
    let again = team.to_test_together().unwrap();
    team.passed_together(&tested);
    assert_eq!(team.state("show"), Some(TaskState::Joining), "old news");
    team.passed_together(&again);
    assert_eq!(team.state("show"), Some(TaskState::NeedsReview));
}

#[test]
fn what_the_user_accepted_stays_and_the_other_side_gives_up_in_the_end() {
    let (mut team, _) = two_passed();
    team.accept("count").unwrap();
    for tip in ["s2", "s3"] {
        let tested = team.to_test_together().unwrap();
        team.failed_together(&tested, failure());
        assert_eq!(team.going_back().len(), 1);
        team.went_back("show", "show-1").unwrap();
        pass(&mut team, "show", tip);
    }
    let tested = team.to_test_together().unwrap();
    team.failed_together(&tested, failure());
    let closed = team.work("show").unwrap().closed();
    let why = Why::SameFailure(failure());
    let agent = "show-1".to_owned();
    let tokens = Some(0);
    assert_eq!(closed, [Closed { agent, why, tokens }]);
    assert!(team.ready().contains(&"show"), "a new agent takes it");
    assert_eq!(team.state("count"), Some(TaskState::Done));
}

#[test]
fn changes_asked_in_a_review_test_the_users_again() {
    let (mut team, tested) = two_passed();
    team.passed_together(&tested);
    pass(&mut team, "page", "p1");
    let page = team.to_test_together().unwrap();
    team.passed_together(&page);
    team.answer_review("count").unwrap();
    assert_eq!(
        states(&team),
        [TaskState::Joining, TaskState::Joining, TaskState::Working]
    );
}

#[test]
fn a_saved_team_keeps_what_it_waits_for() {
    let (mut team, tested) = two_passed();
    let read = |team: &Team| -> Team {
        serde_json::from_str(&serde_json::to_string(team).unwrap()).unwrap()
    };
    assert_eq!(read(&team).to_test_together(), Some(tested.clone()));
    team.failed_together(&tested, failure());
    assert_eq!(read(&team).going_back(), team.going_back());

    let mut old = serde_json::to_value(&team).unwrap();
    old["work"]["page"].as_object_mut().unwrap().remove("code");
    serde_json::from_value::<Team>(old).unwrap();
}
