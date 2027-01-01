use std::path::{Path, PathBuf};
use std::sync::Arc;

use collective::plan::Plan;
use collective::team::Team;
use serde_json::{Value, json};

use crate::agent_activity::Changes;
use crate::team_areas::ProjectAreas;
use crate::team_files::TeamFiles;
use crate::team_goals::{Goals, NewGoal};

/// Its tasks own files of `ruvi-harnessd` and of `ruvi-harness`.
const EXAMPLE: &str = include_str!("../../collective/src/plan/example.toml");
const ROOT: &str = "/p";

fn goals(dir: &Path) -> Goals {
    let changes = Arc::new(Changes::default());
    let goals = Goals::new(changes, TeamFiles::new(dir, 30), ProjectAreas::new(dir));
    goals.load(false).unwrap();
    goals
}

fn set(goals: &Goals, areas: Value) -> Result<(), String> {
    let wanted = serde_json::from_value(areas).unwrap();
    goals.set_areas(Path::new(ROOT), wanted).map(drop)
}

fn two(goals: &Goals) {
    let areas = json!([
        { "name": "Daemon", "paths": ["crates/ruvi-harnessd"] },
        { "name": "Interface", "paths": ["crates/ruvi-harness"] },
    ]);
    set(goals, areas).unwrap();
}

fn add(goals: &Goals, area: Option<&str>) -> Result<Value, String> {
    let new = NewGoal {
        repo_root: PathBuf::from(ROOT),
        backend: "claude".to_owned(),
        team: Team::new(Plan::from_toml(EXAMPLE).unwrap()).unwrap(),
        max_tokens: None,
        area: area.map(str::to_owned),
    };
    let id = goals.add(new).map_err(|err| err.to_string())?;
    Ok(listed(goals, &id))
}

fn listed(goals: &Goals, id: &str) -> Value {
    let all = goals.list();
    all.into_iter().find(|goal| goal["id"] == id).unwrap()
}

#[test]
fn a_goal_goes_to_every_area_its_files_are_in() {
    let dir = tempfile::tempdir().unwrap();
    let goals = goals(dir.path());
    two(&goals);
    let first = add(&goals, None).unwrap();
    let areas = json!([{ "id": "area-1", "place": 1 }, { "id": "area-2", "place": 1 }]);
    assert_eq!(first["areas"], areas);
    assert_eq!(first["place"], 3, "after the two areas");
    let tasks = [&first["tasks"][0], &first["tasks"][1]];
    assert_eq!(tasks.map(|t| &t["area"]), ["area-1", "area-2"]);
    assert_eq!(tasks.map(|t| &t["place"]), [1, 2]);
    let second = add(&goals, None).unwrap();
    assert_eq!(
        (&second["place"], &second["areas"][0]["place"]),
        (&json!(4), &json!(2))
    );
}

#[test]
fn a_goal_stays_where_the_user_put_it() {
    let dir = tempfile::tempdir().unwrap();
    let goals = goals(dir.path());
    set(&goals, json!([{ "name": "Empty" }])).unwrap();
    let goal = add(&goals, Some("area-1")).unwrap();
    assert_eq!(goal["areas"], json!([{ "id": "area-1", "place": 1 }]));
    assert_eq!(goal["place"], Value::Null, "only its team's map shows it");
    assert_eq!(goal["tasks"][0]["area"], "area-1");
    let err = add(&goals, Some("area-7")).unwrap_err();
    assert!(err.contains("no such team"), "{err}");

    let none = add(&goals, None).unwrap();
    assert_eq!(
        (&none["areas"], &none["tasks"][0]["area"]),
        (&json!([]), &Value::Null)
    );
    assert_eq!(
        none["place"], 2,
        "the project's map shows it, after the area"
    );
}

#[test]
fn nothing_moves_and_a_free_place_is_taken_again() {
    let dir = tempfile::tempdir().unwrap();
    let before = goals(dir.path());
    two(&before);
    for _ in 0..3 {
        add(&before, None).unwrap();
    }
    before.change("goal-1", crate::team_goals::Goal::stop);
    before.read(None);
    let place = |goals: &Goals, id| listed(goals, id)["place"].clone();

    let after = goals(dir.path());
    assert_eq!(after.list_areas(), before.list_areas());
    assert_eq!([place(&after, "goal-2"), place(&after, "goal-3")], [4, 5]);
    let new = add(&after, None).unwrap();
    assert_eq!(
        (&new["place"], &new["areas"][0]["place"]),
        (&json!(3), &json!(1))
    );

    let areas = json!([
        { "id": "area-1", "name": "Daemon" },
        { "id": "area-2", "name": "Interface" },
        { "name": "Docs" },
    ]);
    set(&after, areas).unwrap();
    assert_eq!(
        after.list_areas()[2]["place"],
        6,
        "goals are on that map too"
    );
}

#[test]
fn an_area_goes_once_its_goals_are_read() {
    let dir = tempfile::tempdir().unwrap();
    let goals = goals(dir.path());
    two(&goals);
    add(&goals, None).unwrap();
    let err = set(&goals, json!([])).unwrap_err();
    assert!(err.contains("Daemon"), "{err}");
    goals.change("goal-1", crate::team_goals::Goal::stop);
    goals.read(None);
    set(&goals, json!([])).unwrap();
    assert_eq!(goals.list_areas(), Vec::<Value>::new());
}

#[test]
fn hidden_characters_of_a_name_are_seen() {
    let dir = tempfile::tempdir().unwrap();
    let goals = goals(dir.path());
    set(&goals, json!([{ "name": "Inter\u{200b}face" }])).unwrap();
    assert_eq!(goals.list_areas()[0]["name"], "Inter\\u200bface");
}

#[test]
fn the_other_project_of_a_team_is_kept_and_never_this_one() {
    let dir = tempfile::tempdir().unwrap();
    let goals = goals(dir.path());
    let team = |project: &Path| {
        let with = json!({ "project": crate::worktrees::project_key(project), "team": "area-4" });
        json!([{ "name": "Code map", "with": with }])
    };
    let err = set(&goals, team(Path::new(ROOT))).unwrap_err();
    assert!(err.contains("the same one"), "{err}");
    assert_eq!(goals.list_areas(), Vec::<Value>::new());

    let other = team(Path::new("/elsewhere/p"));
    set(&goals, other.clone()).unwrap();
    assert_eq!(goals.list_areas()[0]["with"], other[0]["with"]);
    let after = self::goals(dir.path());
    assert_eq!(after.list_areas(), goals.list_areas());
}
