use std::path::{Path, PathBuf};
use std::sync::Arc;

use collective::plan::Plan;
use collective::team::Team;
use serde_json::{Value, json};

use super::{DraftError, MAX_WAITING, NewDraft};
use crate::agent_activity::Changes;
use crate::team_areas::ProjectAreas;
use crate::team_files::TeamFiles;
use crate::team_goals::{Goals, NewGoal};

fn goals_in(dir: &Path) -> Goals {
    let files = TeamFiles::new(dir, 30);
    Goals::new(Arc::new(Changes::default()), files, ProjectAreas::new(dir))
}

fn text(by: &str, text: &str) -> NewDraft {
    NewDraft {
        repo_root: PathBuf::from("/p"),
        backend: "claude".to_owned(),
        by: by.to_owned(),
        text: text.to_owned(),
    }
}

fn hash(goals: &Goals, id: &str) -> String {
    goals.plan(id).unwrap()["hash"].as_str().unwrap().to_owned()
}

fn task(id: &str) -> String {
    format!(
        "[[task]]\nid = \"{id}\"\ngoal = \"Do {id}\"\nsize = \"small\"\nowns = [\"src/{id}.rs\"]\n\
         [task.test]\nfile = \"tests/{id}.rs\"\nname = \"{id}\"\ncode = \"fn {id}() {{}}\"\n"
    )
}

fn plan(tasks: &[&str]) -> String {
    let tasks: String = tasks.iter().map(|id| task(id)).collect();
    format!("goal = \"All\"\n{tasks}")
}

/// Id, place and one more field of every task listed.
fn tasks(goal: &Value, field: &str) -> Vec<Value> {
    let tasks = goal["tasks"].as_array().unwrap().iter();
    tasks
        .map(|t| json!([t["id"], t["place"], t[field]]))
        .collect()
}

#[test]
fn a_yes_starts_only_the_text_that_was_read() {
    let dir = tempfile::tempdir().unwrap();
    let goals = goals_in(dir.path());
    let id = goals
        .propose(&text("a-1", &plan(&["x", "y"])), None)
        .unwrap();
    let read = hash(&goals, &id);
    let listed = goals.list()[0].clone();
    assert_eq!(
        (&listed["state"], &listed["hash"]),
        (&json!("draft"), &json!(read))
    );
    assert_eq!(
        tasks(&listed, "state"),
        [json!(["x", 1, "draft"]), json!(["y", 2, "draft"])]
    );
    // Nothing that runs goals can see it.
    assert_eq!(goals.look(&id, |_| ()), None);
    assert_eq!(goals.change(&id, super::Goal::stop), None);

    // The agent writes another one while the user reads.
    goals
        .propose(&text("a-1", &plan(&["x", "z"])), Some(&id))
        .unwrap();
    assert_eq!(goals.approve(&id, &read, None), Err(DraftError::Changed));
    assert_eq!(goals.refuse(&id, &read), Err(DraftError::Changed));
    assert_eq!(goals.look(&id, |_| ()), None);

    goals.approve(&id, &hash(&goals, &id), Some(7)).unwrap();
    let ids = goals.look(&id, |goal| goal.team.ready().join(" "));
    assert_eq!(ids.as_deref(), Some("x z"));
    let now = goals.list();
    assert_eq!(now.len(), 1);
    assert_eq!(
        (&now[0]["id"], &now[0]["maxTokens"]),
        (&json!(id), &json!(7))
    );
    assert_eq!(
        goals.approve(&id, &read, None),
        Err(DraftError::Unknown(id))
    );
}

#[test]
fn a_changed_plan_keeps_the_places_and_says_what_changed() {
    let dir = tempfile::tempdir().unwrap();
    let goals = goals_in(dir.path());
    let id = goals
        .propose(&text("a-1", &plan(&["x", "y", "z"])), None)
        .unwrap();
    assert_eq!(
        tasks(&goals.list()[0], "changed")[0],
        json!(["x", 1, false])
    );

    // `x` goes into `z`, and `w` is new.
    let joined = plan(&["w", "y", "z"]).replace("[\"src/z.rs\"]", "[\"src/z.rs\", \"src/x.rs\"]");
    goals.propose(&text("a-1", &joined), Some(&id)).unwrap();
    let listed = goals.list()[0].clone();
    assert_eq!(
        tasks(&listed, "changed"),
        [
            json!(["w", 1, true]),
            json!(["y", 2, false]),
            json!(["z", 3, true])
        ]
    );
    assert_eq!(
        listed["gone"],
        json!([{ "id": "x", "place": 1, "into": "z" }])
    );
}

#[test]
fn an_agent_changes_only_its_own_drafts_and_has_few() {
    let dir = tempfile::tempdir().unwrap();
    let goals = goals_in(dir.path());
    let new = |by| text(by, &plan(&["x"]));
    let id = goals.propose(&new("a-1"), None).unwrap();
    let was = goals.list();
    let refused = goals.propose(&new("a-2"), Some(&id));
    assert_eq!(refused, Err(DraftError::Unknown(id.clone())));
    let mut elsewhere = new("a-1");
    elsewhere.repo_root = PathBuf::from("/q");
    goals.propose(&elsewhere, Some(&id)).unwrap_err();
    let its = |root: &str, by| goals.text_for((Path::new(root), by), &id);
    let root = new("a-1").repo_root;
    let root = root.to_str().unwrap();
    assert_eq!(its(root, "a-1"), Ok(plan(&["x"])));
    its(root, "a-2").unwrap_err();
    its("/q", "a-1").unwrap_err();
    assert_eq!(goals.list(), was);

    for _ in 1..MAX_WAITING {
        goals.propose(&new("a-1"), None).unwrap();
    }
    assert_eq!(goals.propose(&new("a-1"), None), Err(DraftError::TooMany));
    goals.propose(&new("a-1"), Some(&id)).unwrap();
    goals.propose(&new("a-2"), None).unwrap();
}

#[test]
fn an_agent_with_a_task_proposes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let goals = goals_in(dir.path());
    let team = Team::new(Plan::from_toml(&plan(&["x"])).unwrap()).unwrap();
    let new = NewGoal {
        repo_root: PathBuf::from("/p"),
        backend: "claude".to_owned(),
        team,
        max_tokens: None,
        area: None,
    };
    let id = goals.add(new).unwrap();
    goals.change(&id, |goal| goal.team.start("x", "a-1").unwrap());
    let refused = goals.propose(&text("a-1", &plan(&["x"])), None);
    assert_eq!(refused, Err(DraftError::HasTask));

    // Its chat may go on after the user stopped the team.
    goals.change(&id, crate::team_goals::Goal::stop);
    goals.propose(&text("a-1", &plan(&["x"])), None).unwrap();
}

#[test]
fn a_draft_is_on_disk_until_it_is_answered() {
    let dir = tempfile::tempdir().unwrap();
    let goals = goals_in(dir.path());
    let file = |id: &str| dir.path().join(format!("team-drafts/{id}.json"));
    let first = goals.propose(&text("a-1", &plan(&["x"])), None).unwrap();
    let second = goals.propose(&text("a-1", &plan(&["y"])), None).unwrap();

    let again = goals_in(dir.path());
    assert_eq!(
        again.load(false).unwrap(),
        Vec::<String>::new(),
        "none runs by itself"
    );
    assert_eq!(again.list(), goals.list());
    let saved = std::fs::read(file(&first)).unwrap();
    again.approve(&first, &hash(&again, &first), None).unwrap();
    again.refuse(&second, &hash(&again, &second)).unwrap();
    assert!(!file(&first).exists() && !file(&second).exists());
    assert_eq!(again.list().len(), 1);

    // The daemon ended between the two files of a yes: the goal counts.
    std::fs::write(file(&first), &saved).unwrap();
    let third = goals_in(dir.path());
    third.load(false).unwrap();
    assert_eq!(third.list().len(), 1);
    assert!(third.look(&first, |_| ()).is_some() && !file(&first).exists());
}

#[test]
fn a_saved_draft_whose_text_is_not_its_plan_stays_out() {
    let dir = tempfile::tempdir().unwrap();
    let goals = goals_in(dir.path());
    let id = goals.propose(&text("a-1", &plan(&["x"])), None).unwrap();
    let file = dir.path().join(format!("team-drafts/{id}.json"));
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    saved["now"]["text"] = json!(plan(&["y"]));
    std::fs::write(&file, saved.to_string()).unwrap();
    let again = goals_in(dir.path());
    again.load(false).unwrap();
    assert_eq!(again.list(), Vec::<Value>::new());
}

#[test]
fn hidden_characters_show_on_the_pages_and_stay_in_the_text() {
    let dir = tempfile::tempdir().unwrap();
    let goals = goals_in(dir.path());
    let odd = plan(&["x"]).replace("fn x() {}", "// a\u{202e}b\\nfn x() {}");
    let id = goals.propose(&text("a-1", &odd), None).unwrap();
    let page = goals.plan(&id).unwrap();
    let listed = &goals.list()[0];
    assert_eq!(page["pageHash"], listed["pageHash"]);
    assert_eq!(page["tasks"][0]["hash"], listed["tasks"][0]["hash"]);
    assert_eq!(page["text"], json!(odd));
    assert_eq!(page["tasks"][0]["test"]["code"], "// a\\u202eb\nfn x() {}");
}

#[test]
fn the_user_edits_a_draft_and_goes_back_once() {
    let dir = tempfile::tempdir().unwrap();
    let goals = goals_in(dir.path());
    let first = plan(&["x", "y"]);
    let id = goals.propose(&text("a-1", &first), None).unwrap();
    let was = hash(&goals, &id);
    assert_eq!(goals.undo(&id, &was), Err(DraftError::NoOther));

    let both = first.replace("src/y.rs", "src/x.rs");
    let Err(DraftError::Invalid(problems)) = goals.rewrite(&id, &was, &both) else {
        panic!("two tasks own one file");
    };
    let line = both
        .lines()
        .position(|line| line.starts_with("id = \"y\""))
        .unwrap()
        + 1;
    assert_eq!((problems.len(), problems[0].line), (1, line + 3));
    assert_eq!(hash(&goals, &id), was, "a bad text changes nothing");

    let now = goals.rewrite(&id, &was, &plan(&["y"])).unwrap();
    assert_eq!(goals.rewrite(&id, &was, &first), Err(DraftError::Changed));
    assert_eq!(tasks(&goals.list()[0], "changed"), [json!(["y", 2, false])]);
    let again = goals_in(dir.path());
    again.load(false).unwrap();
    assert_eq!(again.undo(&id, &now).unwrap(), was);
    let listed = again.list()[0].clone();
    assert_eq!(listed["canUndo"], false);
    assert_eq!(
        tasks(&listed, "changed"),
        [json!(["x", 1, false]), json!(["y", 2, false])]
    );
}

#[test]
fn going_back_never_takes_the_place_of_another_goal() {
    let dir = tempfile::tempdir().unwrap();
    let goals = goals_in(dir.path());
    let areas =
        json!([{ "name": "X", "paths": ["src/x.rs"] }, { "name": "Y", "paths": ["src/y.rs"] }]);
    let areas = serde_json::from_value(areas).unwrap();
    goals.set_areas(Path::new("/p"), areas).unwrap();
    let mine = goals
        .propose(&text("a-1", &plan(&["x", "y"])), None)
        .unwrap();
    let was = hash(&goals, &mine);
    let now = goals.rewrite(&mine, &was, &plan(&["y"])).unwrap();
    goals.propose(&text("a-2", &plan(&["x"])), None).unwrap();
    goals.undo(&mine, &now).unwrap();
    let listed = goals.list();
    let places: Vec<&Value> = listed.iter().map(|goal| &goal["areas"][0]).collect();
    assert_eq!(places[0]["id"], places[1]["id"]);
    assert_ne!(places[0]["place"], places[1]["place"]);
}
