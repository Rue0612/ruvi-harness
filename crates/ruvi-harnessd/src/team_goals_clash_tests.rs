use std::path::Path;

use collective::plan::Plan;
use collective::team::{Code, Team};
use serde_json::{Value, json};

use super::super::tests::{no_areas, no_files};
use super::*;
use crate::team_goals::NewGoal;

const PROJECT: &str = "/p";
const TASK: &str = "edit";

fn goals() -> Goals {
    Goals::new(std::sync::Arc::default(), no_files(), no_areas())
}

/// Commits that only need to differ.
fn code(tip: &str) -> Code {
    Code {
        head: "head".to_owned(),
        base: "head".to_owned(),
        tip: Some(tip.to_owned()),
        with: Vec::new(),
    }
}

/// A goal in `project` whose only task waits for the review of `agent`'s
/// work.
fn reviewed(goals: &Goals, project: &str, agent: &str) -> String {
    let plan = format!(
        r#"
goal = "Goal of {agent}"
[[task]]
id = "{TASK}"
goal = "Edit it"
size = "small"
owns = ["src/{agent}.rs"]
[task.test]
file = "tests/edit.rs"
name = "it_works"
code = "fn it_works() {{}}"
"#
    );
    let id = goals.add(NewGoal {
        repo_root: project.into(),
        backend: "claude".to_owned(),
        team: Team::new(Plan::from_toml(&plan).unwrap()).unwrap(),
        max_tokens: None,
        area: None,
    });
    let id = id.unwrap();
    goals.change(&id, |goal| {
        goal.team.start(TASK, agent).unwrap();
        goal.team.started_from(TASK, agent, code(agent)).unwrap();
        goal.team.passed(TASK, agent).unwrap();
    });
    id
}

/// What the only task of goal `id` says about others.
fn clashes(goals: &Goals, id: &str) -> Value {
    let list = goals.list();
    let goal = list.iter().find(|goal| goal["id"] == id).unwrap();
    goal["tasks"][0]["clashes"].clone()
}

/// Two goals whose works fail together.
fn two_that_clash() -> (Goals, [String; 2]) {
    let goals = goals();
    let ids = ["claude-1", "claude-2"].map(|agent| reviewed(&goals, PROJECT, agent));
    let [pair] = goals.pairs(&ids[1]).unwrap().try_into().unwrap();
    goals.clash(pair.map(|work| work.side()), ClashWhy::Fails);
    (goals, ids)
}

#[test]
fn a_reviewed_work_is_paired_with_those_of_older_goals() {
    let goals = goals();
    let first = reviewed(&goals, PROJECT, "claude-1");
    reviewed(&goals, "/q", "claude-2");
    let last = reviewed(&goals, PROJECT, "claude-3");
    assert_eq!(goals.pairs(&first), Some(Vec::new()), "no older one");
    let [[older, newer]] = goals.pairs(&last).unwrap().try_into().unwrap();
    assert_eq!((older.goal, newer.goal), (first.clone(), last.clone()));
    assert_eq!(older.works, [code("claude-1")]);
    assert_eq!(newer.task.id, TASK);

    goals.change(&first, Goal::stop);
    assert_eq!(goals.pairs(&last), Some(Vec::new()));
    assert_eq!(goals.pairs(&first), None);
}

#[test]
fn both_tasks_say_that_they_fail_together() {
    let (goals, [first, second]) = two_that_clash();
    let with =
        |id: &str, name: &str| json!([{ "goal": id, "name": name, "task": TASK, "why": "fails" }]);
    assert_eq!(clashes(&goals, &first), with(&second, "Goal of claude-2"));
    assert_eq!(clashes(&goals, &second), with(&first, "Goal of claude-1"));
}

#[test]
fn the_other_one_still_says_it_once_one_is_accepted() {
    let (goals, [first, second]) = two_that_clash();
    goals.change(&first, |goal| goal.accept(TASK).unwrap());
    assert_eq!(clashes(&goals, &first), json!([]));
    assert_eq!(clashes(&goals, &second)[0]["goal"], first);
}

#[test]
fn only_accepted_code_is_for_the_other_agent() {
    let (goals, [first, _]) = two_that_clash();
    let root = Path::new(PROJECT);
    assert_eq!(goals.accepted_clashes(root, "claude-2"), []);
    goals.change(&first, |goal| goal.accept(TASK).unwrap());
    let work = ("head".to_owned(), "claude-1".to_owned());
    assert_eq!(goals.accepted_clashes(root, "claude-2"), [work]);
    assert_eq!(goals.accepted_clashes(root, "claude-1"), []);
    assert_eq!(goals.accepted_clashes(Path::new("/q"), "claude-2"), []);
}

#[test]
fn a_stopped_goal_clashes_with_nobody() {
    let (goals, [first, second]) = two_that_clash();
    goals.change(&second, Goal::stop);
    assert_eq!(clashes(&goals, &first), json!([]));
    assert_eq!(clashes(&goals, &second), json!([]));
}

#[test]
fn a_work_that_changed_does_not_clash_any_more() {
    let (goals, [first, second]) = two_that_clash();
    let sides = goals.clashing(&first);
    assert_eq!(sides[0].tip, "claude-1");
    goals.moved(&sides[0], "claude-1");
    assert_ne!(clashes(&goals, &second), json!([]), "it is where it was");
    goals.moved(&sides[0], "fixed");
    assert_eq!(clashes(&goals, &second), json!([]));
    assert_eq!(goals.clashing(&first), []);
}

#[test]
fn a_clash_found_too_late_is_not_kept() {
    let goals = goals();
    let ids = ["claude-1", "claude-2"].map(|agent| reviewed(&goals, PROJECT, agent));
    let [pair] = goals.pairs(&ids[1]).unwrap().try_into().unwrap();
    for id in &ids {
        goals.change(id, |goal| goal.accept(TASK).unwrap());
    }
    goals.clash(pair.map(|work| work.side()), ClashWhy::SameCode);
    assert_eq!(goals.clashing(&ids[0]), []);
}
