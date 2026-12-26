use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use collective::plan::{Item, Plan};
use collective::team::Team;
use collective::team::areas::WantedArea;
use serde_json::{Value, json};

use crate::agent_activity::Changes;
use crate::team_areas::ProjectAreas;
use crate::team_files::TeamFiles;
use collective::team::areas::MAX_PLACE;

use crate::team_goals::{Goals, NewDraft, NewGoal};

const EXAMPLE: &str = include_str!("../../collective/src/plan/example.toml");
const ROOT: &str = "/p";

/// Goals of a project with two teams, at places 1 and 2.
fn teams(dir: &Path, changes: &Arc<Changes>) -> Goals {
    let goals = Goals::new(
        Arc::clone(changes),
        TeamFiles::new(dir, 30),
        ProjectAreas::new(dir),
    );
    goals.load().unwrap();
    if goals.areas(Path::new(ROOT)).list().is_empty() {
        let area = |name: &str, path: &str| WantedArea {
            id: None,
            name: name.to_owned(),
            paths: vec![Item::try_from(path.to_owned()).unwrap()],
        };
        let wanted = vec![
            area("Daemon", "crates/ruvi-harnessd"),
            area("Interface", "crates/ruvi-harness"),
        ];
        goals.set_areas(Path::new(ROOT), wanted).unwrap();
    }
    goals
}

/// A goal of both teams, which the project's map shows: at place 3.
fn add(goals: &Goals, root: &str) -> String {
    let new = NewGoal {
        repo_root: PathBuf::from(root),
        backend: "claude".to_owned(),
        team: Team::new(Plan::from_toml(EXAMPLE).unwrap()).unwrap(),
        max_tokens: None,
        area: None,
    };
    goals.add(new).unwrap()
}

fn wanted(places: &[(&str, u32)]) -> BTreeMap<String, u32> {
    places
        .iter()
        .map(|(id, n)| ((*id).to_owned(), *n))
        .collect()
}

fn set(goals: &Goals, teams: &[(&str, u32)], them: &[(&str, u32)]) -> Result<(), String> {
    goals.set_places(Path::new(ROOT), &wanted(teams), &wanted(them))
}

/// The places of the teams, and then of the goals, as `agent/list` has them.
fn places(goals: &Goals) -> Vec<Value> {
    let areas = goals.list_areas().into_iter().map(|a| a["place"].clone());
    areas
        .chain(goals.list().iter().map(|goal| goal["place"].clone()))
        .collect()
}

#[test]
fn cards_change_places_and_stay_there_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let goals = teams(dir.path(), &Arc::default());
    let goal = add(&goals, ROOT);
    assert_eq!(places(&goals), [json!(1), json!(2), json!(3)]);

    set(&goals, &[("area-1", 3), ("area-2", 1)], &[(&goal, 2)]).unwrap();
    assert_eq!(places(&goals), [json!(3), json!(1), json!(2)]);
    let again = teams(dir.path(), &Arc::default());
    assert_eq!(places(&again), [json!(3), json!(1), json!(2)]);
}

#[test]
fn two_cards_never_take_one_place_and_nothing_moves_then() {
    let dir = tempfile::tempdir().unwrap();
    let goals = teams(dir.path(), &Arc::default());
    let goal = add(&goals, ROOT);
    set(&goals, &[("area-1", 1), ("area-2", 2)], &[(&goal, 3)]).unwrap();

    // Onto a team that stays, onto the goal, and two on one place.
    set(&goals, &[("area-1", 2)], &[]).unwrap_err();
    set(&goals, &[("area-1", 3)], &[]).unwrap_err();
    set(&goals, &[("area-1", 7)], &[(&goal, 7)]).unwrap_err();
    assert_eq!(places(&goals), [json!(1), json!(2), json!(3)]);
}

#[test]
fn only_cards_of_the_projects_map_move() {
    let dir = tempfile::tempdir().unwrap();
    let goals = teams(dir.path(), &Arc::default());
    let goal = add(&goals, ROOT);
    let other = add(&goals, "/q");
    let one_team = NewGoal {
        repo_root: PathBuf::from(ROOT),
        backend: "claude".to_owned(),
        team: Team::new(
            Plan::from_toml(&EXAMPLE.replace("crates/ruvi-harness/", "crates/ruvi-harnessd/"))
                .unwrap(),
        )
        .unwrap(),
        max_tokens: None,
        area: None,
    };
    let one_team = goals.add(one_team).unwrap();

    set(&goals, &[("area-9", 5)], &[]).unwrap_err();
    set(&goals, &[], &[("goal-9", 5)]).unwrap_err();
    set(&goals, &[], &[(&other, 5)]).unwrap_err();
    set(&goals, &[], &[(&one_team, 5)]).unwrap_err();
    set(&goals, &[], &[(&goal, 0)]).unwrap_err();
    set(&goals, &[], &[(&goal, MAX_PLACE + 1)]).unwrap_err();
    set(&goals, &[], &[(&goal, MAX_PLACE)]).unwrap();
}

#[test]
fn a_draft_keeps_the_place_it_was_moved_to() {
    let dir = tempfile::tempdir().unwrap();
    let goals = teams(dir.path(), &Arc::default());
    let new = NewDraft {
        repo_root: PathBuf::from(ROOT),
        backend: "claude".to_owned(),
        by: "claude-1".to_owned(),
        text: EXAMPLE.to_owned(),
    };
    let draft = goals.propose(&new, None).unwrap();
    set(&goals, &[], &[(&draft, 8)]).unwrap();
    assert_eq!(places(&teams(dir.path(), &Arc::default()))[2], 8);

    let hash = goals.list()[0]["hash"].as_str().unwrap().to_owned();
    goals.approve(&draft, &hash, None).unwrap();
    assert_eq!(places(&goals)[2], 8);
}

#[test]
fn only_a_move_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let changes = Arc::new(Changes::default());
    let goals = teams(dir.path(), &changes);
    let goal = add(&goals, ROOT);
    set(&goals, &[("area-1", 1)], &[(&goal, 3)]).unwrap();
    let seen = changes.count();

    set(&goals, &[("area-1", 1)], &[(&goal, 3)]).unwrap();
    assert_eq!(changes.count(), seen, "they are there already");
    set(&goals, &[], &[(&goal, 4)]).unwrap();
    assert_eq!(changes.count(), seen + 1);
}

/// Which cards were put somewhere: the teams, and then the goals.
fn chosen(goals: &Goals) -> Vec<Value> {
    let areas = goals.list_areas().into_iter().map(|a| a["chosen"].clone());
    areas
        .chain(goals.list().iter().map(|goal| goal["chosen"].clone()))
        .collect()
}

#[test]
fn a_card_that_was_put_somewhere_says_so_also_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let goals = teams(dir.path(), &Arc::default());
    let goal = add(&goals, ROOT);
    assert_eq!(chosen(&goals), [false, false, false].map(Value::from));

    // Also one that stays on its number.
    set(&goals, &[("area-1", 1)], &[(&goal, 4)]).unwrap();
    let expected = [true, false, true].map(Value::from);
    assert_eq!(chosen(&goals), expected);
    assert_eq!(chosen(&teams(dir.path(), &Arc::default())), expected);
}

#[test]
fn a_team_that_was_never_put_anywhere_makes_room() {
    let dir = tempfile::tempdir().unwrap();
    let goals = teams(dir.path(), &Arc::default());
    let goal = add(&goals, ROOT);

    // The second team holds the number 2, and was never on the map.
    set(&goals, &[("area-1", 1)], &[(&goal, 2)]).unwrap();
    assert_eq!(places(&goals), [json!(1), json!(3), json!(2)]);
}
