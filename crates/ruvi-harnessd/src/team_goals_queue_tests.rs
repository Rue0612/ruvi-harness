use std::path::{Path, PathBuf};
use std::sync::Arc;

use collective::plan::Plan;
use collective::team::Team;

use super::super::{Goals, NewGoal};
use crate::agent_activity::Changes;
use crate::team_areas::ProjectAreas;
use crate::team_files::TeamFiles;

const PROJECT: &str = "/p";
const NOWHERE: &str = "/nonexistent";
const TASK: &str = "edit";
const AGENT: &str = "claude-1";

fn goals() -> Goals {
    let files = TeamFiles::new(Path::new(NOWHERE), 0);
    let areas = ProjectAreas::new(Path::new(NOWHERE));
    Goals::new(Arc::new(Changes::default()), files, areas)
}

/// A goal in `project` with one task, which owns `item`.
fn add(goals: &Goals, project: &str, item: &str) -> String {
    let plan = format!(
        r#"
goal = "Change it"
[[task]]
id = "{TASK}"
goal = "Edit it"
size = "small"
owns = ["{item}"]
[task.test]
file = "tests/edit.rs"
name = "it_works"
code = "fn it_works() {{}}"
"#
    );
    let new = NewGoal {
        repo_root: PathBuf::from(project),
        backend: "claude".to_owned(),
        team: Team::new(Plan::from_toml(&plan).unwrap()).unwrap(),
        max_tokens: None,
        area: None,
    };
    goals.add(new).unwrap()
}

fn start(goals: &Goals, id: &str) -> bool {
    goals.start(id, TASK, |goal| goal.team.start(TASK, AGENT).is_ok())
}

fn is_ready(goals: &Goals, id: &str) -> bool {
    !goals.ready(id).unwrap().is_empty()
}

#[test]
fn two_goals_take_turns_on_one_file() {
    let goals = goals();
    let first = add(&goals, PROJECT, "src/main.rs");
    let second = add(&goals, PROJECT, "src/main.rs");
    assert!(is_ready(&goals, &first));
    assert!(!is_ready(&goals, &second));
    assert!(!start(&goals, &second), "not its turn");

    assert!(start(&goals, &first));
    goals.change(&first, |goal| goal.team.passed(TASK, AGENT).unwrap());
    assert!(!is_ready(&goals, &second), "the user has not accepted it");

    goals.change(&first, |goal| goal.accept(TASK).unwrap());
    assert!(start(&goals, &second));
}

#[test]
fn a_stopped_goal_gives_its_turn_away() {
    let goals = goals();
    let first = add(&goals, PROJECT, "src/main.rs");
    let second = add(&goals, PROJECT, "src/main.rs");
    assert!(start(&goals, &first));
    goals.change(&first, super::super::Goal::stop);
    assert_eq!(goals.ready(&first), None);
    assert!(is_ready(&goals, &second));
}

#[test]
fn other_projects_and_other_code_do_not_wait() {
    let goals = goals();
    let first = add(&goals, PROJECT, "src/main.rs::run");
    let elsewhere = add(&goals, "/q", "src/main.rs");
    let beside = add(&goals, PROJECT, "src/main.rs::usage");
    for id in [first, elsewhere, beside] {
        assert!(start(&goals, &id), "{id}");
    }
}

#[test]
fn the_tenth_goal_waits_for_the_ninth() {
    let goals = goals();
    for _ in 1..9 {
        add(&goals, "/q", "src/main.rs");
    }
    let ninth = add(&goals, PROJECT, "src/main.rs");
    let tenth = add(&goals, PROJECT, "src/main.rs");
    assert!(is_ready(&goals, &ninth));
    assert!(!is_ready(&goals, &tenth));
}

/// The goals that the card of the only task of goal `id` says it waits for.
fn waits_for(goals: &Goals, id: &str) -> Vec<String> {
    let list = goals.list();
    let goal = list.iter().find(|goal| goal["id"] == id).unwrap();
    let others = goal["tasks"][0]["waitsFor"].as_array().unwrap();
    let ids = others.iter().map(|other| {
        assert_eq!(other["name"], "Change it");
        other["goal"].as_str().unwrap().to_owned()
    });
    ids.collect()
}

#[test]
fn a_task_says_which_goals_it_waits_for() {
    let goals = goals();
    let ids: Vec<_> = (0..11)
        .map(|_| add(&goals, PROJECT, "src/main.rs"))
        .collect();
    assert_eq!(waits_for(&goals, &ids[0]), [""; 0], "it is the first");
    assert_eq!(waits_for(&goals, &ids[10]), ids[..10], "in their order");

    assert!(start(&goals, &ids[0]));
    goals.change(&ids[0], |goal| goal.team.passed(TASK, AGENT).unwrap());
    assert_eq!(waits_for(&goals, &ids[1]), ids[..1]);
    goals.change(&ids[0], |goal| goal.accept(TASK).unwrap());
    assert!(start(&goals, &ids[1]));
    assert_eq!(waits_for(&goals, &ids[1]), [""; 0], "it works");
}
