use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use collective::plan::Plan;
use collective::team::{Code, Failure, Team, Why};
use serde_json::json;

use super::{Goal, Goals, NewGoal};
use crate::agent_activity::Changes;
use crate::team_areas::ProjectAreas;
use crate::team_files::TeamFiles;

const EXAMPLE: &str = include_str!("../../collective/src/plan/example.toml");

/// With no days, nothing is written.
pub(super) fn no_files() -> TeamFiles {
    TeamFiles::new(Path::new("/nonexistent"), 0)
}

pub(super) fn no_areas() -> ProjectAreas {
    ProjectAreas::new(Path::new("/nonexistent"))
}

fn goals() -> (Goals, String) {
    goals_in(no_files())
}

fn goals_in(files: TeamFiles) -> (Goals, String) {
    let goals = Goals::new(Arc::new(Changes::default()), files, no_areas());
    let id = goals
        .add(NewGoal {
            repo_root: PathBuf::from("/p"),
            backend: "claude".to_owned(),
            team: Team::new(Plan::from_toml(EXAMPLE).unwrap()).unwrap(),
            max_tokens: Some(100),
            area: None,
        })
        .unwrap();
    (goals, id)
}

fn finish(goals: &Goals, id: &str) {
    goals.change(id, |goal| {
        for task in ["save-tokens", "show-tokens"] {
            goal.team.start(task, "claude-1").unwrap();
            goal.team.passed(task, "claude-1").unwrap();
            goal.accept(task).unwrap();
        }
    });
}

#[test]
fn a_goal_is_listed_with_its_tasks() {
    let (goals, id) = goals();
    goals.change(&id, |goal| {
        goal.team.start("save-tokens", "claude-1").unwrap();
        goal.team.spent("save-tokens", 30);
        let why = Why::SameFailure(Failure {
            message: "left: 1".to_owned(),
            at: Some("src/a.rs:1:2".to_owned()),
        });
        goal.team.close("save-tokens", "claude-1", why).unwrap();
        goal.team.start("save-tokens", "claude-2").unwrap();
    });
    let listed = goals.list();
    let goal = &listed[0];
    assert_eq!(goal["id"], "goal-1");
    assert_eq!(goal["repoRoot"], "/p");
    assert_eq!(goal["state"], "running");
    assert_eq!(
        (&goal["done"], &goal["total"], &goal["running"]),
        (&json!(0), &json!(2), &json!(1))
    );
    assert_eq!(
        (&goal["tokens"], &goal["maxTokens"]),
        (&json!(30), &json!(100))
    );
    let task = &goal["tasks"][0];
    assert_eq!(
        (&task["id"], &task["state"], &task["agent"]),
        (&json!("save-tokens"), &json!("working"), &json!("claude-2"))
    );
    assert_eq!(task["test"], "a_chat_adds_up_the_tokens_of_its_turns");
    assert_eq!(
        task["closed"],
        json!([{ "agent": "claude-1", "why": "same_failure", "tokens": 30,
            "failure": { "message": "left: 1", "at": "src/a.rs:1:2" } }])
    );
    assert_eq!(goal["tasks"][1]["needs"], json!(["ChatTokens"]));
}

#[test]
fn a_goal_is_listed_with_what_its_tasks_share() {
    let (goals, id) = goals();
    let contract = goals.list()[0]["contracts"][0].clone();
    assert_eq!(contract["name"], "ChatTokens");
    assert_eq!(contract["version"], 1);
    assert_eq!(contract["owner"], "save-tokens");
    assert_eq!(contract["users"], json!(["show-tokens"]));

    let tests = goals.look(&id, Goal::tests).unwrap();
    goals.change(&id, Goal::stop);
    assert!(tests.is_stopped(), "a test that runs ends with the goal");
}

#[test]
fn a_task_that_waits_for_the_other_side_is_joining() {
    let (goals, id) = goals();
    goals.change(&id, |goal| {
        let code = Code {
            head: "h".to_owned(),
            base: "b".to_owned(),
            tip: None,
            with: vec!["show-tokens".to_owned()],
        };
        let task = "save-tokens";
        goal.team.start(task, "claude-1").unwrap();
        goal.team.started_from(task, "claude-1", code).unwrap();
        goal.team.passed(task, "claude-1").unwrap();
    });
    let task = goals.list()[0]["tasks"][0].clone();
    assert_eq!(
        (&task["state"], &task["agent"]),
        (&json!("joining"), &json!("claude-1"))
    );
}

#[test]
fn the_code_of_the_tests_is_not_listed() {
    let (goals, _) = goals();
    let listed = json!(goals.list()).to_string();
    assert!(!listed.contains("assert"), "{listed}");
}

#[test]
fn hidden_characters_of_the_plan_are_seen_in_the_list() {
    let text = EXAMPLE.replace("The list of saved", "The\u{200b} list of saved");
    let goals = Goals::new(Arc::new(Changes::default()), no_files(), no_areas());
    goals
        .add(NewGoal {
            repo_root: PathBuf::from("/p"),
            backend: "claude".to_owned(),
            team: Team::new(Plan::from_toml(&text).unwrap()).unwrap(),
            max_tokens: None,
            area: None,
        })
        .unwrap();
    let name = goals.list()[0]["name"].as_str().unwrap().to_owned();
    assert!(name.starts_with("The\\u200b list"), "{name}");
}

#[test]
fn a_finished_goal_stays_until_it_is_read() {
    let (goals, id) = goals();
    assert_eq!(goals.read(Some(&id)), Vec::<String>::new(), "it still runs");
    finish(&goals, &id);
    let listed = goals.list();
    assert_eq!(listed[0]["state"], "done");
    assert!(listed[0]["doneAt"].as_u64().is_some_and(|at| at > 0));
    assert_eq!(goals.read(Some("goal-9")), Vec::<String>::new());
    assert_eq!(goals.read(None), [id]);
    assert_eq!(goals.list().len(), 0);
}

#[test]
fn a_number_is_not_given_twice() {
    let (goals, id) = goals();
    finish(&goals, &id);
    goals.read(None);
    let again = goals
        .add(NewGoal {
            repo_root: PathBuf::from("/p"),
            backend: "claude".to_owned(),
            team: Team::new(Plan::from_toml(EXAMPLE).unwrap()).unwrap(),
            max_tokens: None,
            area: None,
        })
        .unwrap();
    assert_eq!(again, "goal-2");
}

#[test]
fn a_goal_over_its_tokens_pauses_until_it_gets_more() {
    let (goals, id) = goals();
    let paused = |goals: &Goals| goals.look(&id, |goal| goal.team.paused().is_some());
    goals.change(&id, |goal| goal.spent("save-tokens", 99));
    assert_eq!(paused(&goals), Some(false));
    goals.change(&id, |goal| goal.spent("save-tokens", 1));
    assert_eq!(paused(&goals), Some(true));
    goals.change(&id, |goal| goal.go_on(None));
    assert_eq!(paused(&goals), Some(true), "the limit is the same");
    goals.change(&id, |goal| goal.go_on(Some(200)));
    assert_eq!(paused(&goals), Some(false));
}

#[test]
fn only_a_change_is_told() {
    let changes = Arc::new(Changes::default());
    let goals = Goals::new(Arc::clone(&changes), no_files(), no_areas());
    assert_eq!(goals.list().len(), 0);
    goals.look("goal-1", |_| ());
    goals.change("goal-1", |_| ());
    assert_eq!(changes.count(), 0);
}

/// The goals after the daemon started again.
fn again(dir: &Path, days: u32) -> Goals {
    let goals = Goals::new(
        Arc::new(Changes::default()),
        TeamFiles::new(dir, days),
        ProjectAreas::new(dir),
    );
    goals.load(false).unwrap();
    goals
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir.join("teams"));
    entries.map_or(Vec::new(), |entries| {
        entries.map(|entry| entry.unwrap().path()).collect()
    })
}

/// Makes the file as old as `days`.
fn age(file: &Path, days: u64) {
    let then = SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60);
    let file = std::fs::File::options().write(true).open(file).unwrap();
    file.set_modified(then).unwrap();
}

#[test]
fn a_goal_comes_back_paused_with_what_was_done() {
    let dir = tempfile::tempdir().unwrap();
    let (goals, id) = goals_in(TeamFiles::new(dir.path(), 30));
    goals.change(&id, |goal| {
        goal.team.start("save-tokens", "claude-1").unwrap();
        goal.spent("save-tokens", 30);
    });
    let mut before = goals.list();
    before[0]["state"] = json!("paused");
    before[0]["paused"] = json!("the harness started again");

    let goals = again(dir.path(), 30);
    let after = goals.list();
    assert_eq!(after[0]["tasks"][0], before[0]["tasks"][0]);
    assert_eq!(after[0]["tokens"], 30);
    assert_eq!(after[0]["paused"], before[0]["paused"]);
    assert_eq!(after[0]["state"], "paused");
    let working = goals.look(&id, super::Goal::working).unwrap();
    assert_eq!(working, [("save-tokens".to_owned(), "claude-1".to_owned())]);
}

#[test]
fn a_goal_that_waits_for_the_user_is_not_paused_again() {
    let dir = tempfile::tempdir().unwrap();
    let (goals, id) = goals_in(TeamFiles::new(dir.path(), 30));
    goals.change(&id, |goal| {
        for task in ["save-tokens", "show-tokens"] {
            goal.team.start(task, "claude-1").unwrap();
            goal.team.passed(task, "claude-1").unwrap();
        }
    });
    assert_eq!(again(dir.path(), 30).list(), goals.list());
}

#[test]
fn only_the_user_can_read_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let _goals = goals_in(TeamFiles::new(dir.path(), 30));
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir.path().join("teams")), 0o700);
    assert_eq!(mode(&files(dir.path())[0]), 0o600);
}

#[test]
fn a_goal_leaves_the_disk_once_read_or_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let (goals, id) = goals_in(TeamFiles::new(dir.path(), 30));
    finish(&goals, &id);
    assert_eq!(files(dir.path()).len(), 1, "it was not read yet");
    goals.read(None);
    assert_eq!(files(dir.path()).len(), 0);

    let (goals, id) = goals_in(TeamFiles::new(dir.path(), 30));
    assert_eq!(files(dir.path()).len(), 1);
    goals.change(&id, super::Goal::stop);
    assert_eq!(files(dir.path()).len(), 0);
    goals.change(&id, |goal| goal.spent("save-tokens", 1));
    assert_eq!(
        files(dir.path()).len(),
        0,
        "late news does not bring it back"
    );
}

#[test]
fn an_idle_goal_goes_after_its_days() {
    let dir = tempfile::tempdir().unwrap();
    let (goals, _) = goals_in(TeamFiles::new(dir.path(), 30));
    let file = files(dir.path())[0].clone();
    age(&file, 29);
    goals.tidy().unwrap();
    assert_eq!(goals.list().len(), 1);
    age(&file, 31);
    goals.tidy().unwrap();
    assert_eq!(goals.list().len(), 0);
    assert_eq!(files(dir.path()).len(), 0);

    let _goals = goals_in(TeamFiles::new(dir.path(), 30));
    age(&file, 31);
    assert_eq!(again(dir.path(), 30).list().len(), 0);
}

#[test]
fn no_days_write_nothing_and_delete_what_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let _kept = goals_in(TeamFiles::new(dir.path(), 30));
    let goals = again(dir.path(), 0);
    assert_eq!(files(dir.path()).len(), 0);
    let (new, id) = goals_in(TeamFiles::new(dir.path(), 0));
    new.change(&id, |goal| goal.spent("save-tokens", 1));
    new.tidy().unwrap();
    assert_eq!(new.list().len(), 1, "it still runs");
    assert_eq!((files(dir.path()).len(), goals.list().len()), (0, 0));
}

#[test]
fn a_damaged_file_stays_out_and_its_number_is_not_given_again() {
    let dir = tempfile::tempdir().unwrap();
    let _kept = goals_in(TeamFiles::new(dir.path(), 30));
    std::fs::write(&files(dir.path())[0], "{").unwrap();
    let goals = again(dir.path(), 30);
    assert_eq!(goals.list().len(), 0);
    let new = NewGoal {
        repo_root: PathBuf::from("/p"),
        backend: "claude".to_owned(),
        team: Team::new(Plan::from_toml(EXAMPLE).unwrap()).unwrap(),
        max_tokens: None,
        area: None,
    };
    assert_eq!(goals.add(new).unwrap(), "goal-2");
}
