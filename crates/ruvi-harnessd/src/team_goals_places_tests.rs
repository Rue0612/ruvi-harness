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
    goals.load(false).unwrap();
    if goals.areas(Path::new(ROOT)).list().is_empty() {
        let area = |name: &str, path: &str| WantedArea {
            id: None,
            name: name.to_owned(),
            paths: vec![Item::try_from(path.to_owned()).unwrap()],
            with: None,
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

fn set(goals: &Goals, them: &[(&str, u32)]) -> Result<(), String> {
    goals.set_places(Path::new(ROOT), &wanted(&[]), &wanted(them))
}

/// The places of the goals, and whether each was picked.
fn places(goals: &Goals) -> Vec<(Value, Value)> {
    let goals = goals.list().into_iter();
    goals
        .map(|goal| (goal["place"].clone(), goal["chosen"].clone()))
        .collect()
}

fn at(numbers: &[(u32, bool)]) -> Vec<(Value, Value)> {
    let each = numbers.iter();
    each.map(|&(n, chosen)| (json!(n), json!(chosen))).collect()
}

#[test]
fn a_goal_keeps_the_place_it_was_put_at_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let goals = teams(dir.path(), &Arc::default());
    let goal = add(&goals, ROOT);
    assert_eq!(places(&goals), at(&[(3, false)]));

    set(&goals, &[(&goal, 7)]).unwrap();
    assert_eq!(places(&goals), at(&[(7, true)]));
    assert_eq!(
        places(&teams(dir.path(), &Arc::default())),
        at(&[(7, true)])
    );
}

#[test]
fn two_goals_never_take_one_place_and_nothing_changes_then() {
    let dir = tempfile::tempdir().unwrap();
    let goals = teams(dir.path(), &Arc::default());
    let (first, second) = (add(&goals, ROOT), add(&goals, ROOT));

    set(&goals, &[(&second, 3)]).unwrap_err();
    set(&goals, &[(&first, 8), (&second, 8)]).unwrap_err();
    assert_eq!(places(&goals), at(&[(3, false), (4, false)]));
    set(&goals, &[(&first, 4), (&second, 3)]).unwrap();
    // A team that was never put anywhere only has a number.
    set(&goals, &[(&first, 1)]).unwrap();
}

#[test]
fn only_goals_of_the_projects_map_are_put_somewhere() {
    let dir = tempfile::tempdir().unwrap();
    let goals = teams(dir.path(), &Arc::default());
    let goal = add(&goals, ROOT);
    let other = add(&goals, "/q");
    let text = EXAMPLE.replace("crates/ruvi-harness/", "crates/ruvi-harnessd/");
    let one_team = NewGoal {
        repo_root: PathBuf::from(ROOT),
        backend: "claude".to_owned(),
        team: Team::new(Plan::from_toml(&text).unwrap()).unwrap(),
        max_tokens: None,
        area: None,
    };
    let one_team = goals.add(one_team).unwrap();

    set(&goals, &[("goal-9", 5)]).unwrap_err();
    set(&goals, &[(&other, 5)]).unwrap_err();
    set(&goals, &[(&one_team, 5)]).unwrap_err();
    set(&goals, &[(&goal, 0)]).unwrap_err();
    set(&goals, &[(&goal, MAX_PLACE + 1)]).unwrap_err();
    set(&goals, &[(&goal, MAX_PLACE)]).unwrap();
}

#[test]
fn a_draft_keeps_the_place_it_was_put_at() {
    let dir = tempfile::tempdir().unwrap();
    let goals = teams(dir.path(), &Arc::default());
    let new = NewDraft {
        repo_root: PathBuf::from(ROOT),
        backend: "claude".to_owned(),
        by: "claude-1".to_owned(),
        text: EXAMPLE.to_owned(),
    };
    let draft = goals.propose(&new, None).unwrap();
    set(&goals, &[(&draft, 8)]).unwrap();
    assert_eq!(
        places(&teams(dir.path(), &Arc::default())),
        at(&[(8, true)])
    );

    let hash = goals.list()[0]["hash"].as_str().unwrap().to_owned();
    goals.approve(&draft, &hash, None).unwrap();
    assert_eq!(places(&goals), at(&[(8, true)]));
}

#[test]
fn only_a_change_of_place_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let changes = Arc::new(Changes::default());
    let goals = teams(dir.path(), &changes);
    let goal = add(&goals, ROOT);
    set(&goals, &[(&goal, 3)]).unwrap();
    let seen = changes.count();

    set(&goals, &[(&goal, 3)]).unwrap();
    assert_eq!(changes.count(), seen, "it is there already");
    set(&goals, &[(&goal, 4)]).unwrap();
    assert_eq!(changes.count(), seen + 1);
}

fn set_teams(goals: &Goals, teams: &[(&str, u32)]) -> Result<(), String> {
    goals.set_places(Path::new(ROOT), &wanted(teams), &wanted(&[]))
}

/// The place of each team, and whether it was picked.
fn team_places(goals: &Goals) -> Vec<(Value, Value)> {
    let areas = goals.list_areas().into_iter();
    areas
        .map(|area| (area["place"].clone(), area["chosen"].clone()))
        .collect()
}

#[test]
fn a_team_keeps_the_place_it_was_put_at_and_shares_it_with_no_card() {
    let dir = tempfile::tempdir().unwrap();
    let goals = teams(dir.path(), &Arc::default());
    let goal = add(&goals, ROOT);
    set(&goals, &[(&goal, 5)]).unwrap();

    set_teams(&goals, &[("area-9", 6)]).unwrap_err();
    set_teams(&goals, &[("area-1", 5)]).unwrap_err();
    set_teams(&goals, &[("area-1", 6), ("area-2", 6)]).unwrap_err();
    set_teams(&goals, &[("area-1", 6)]).unwrap();
    set(&goals, &[(&goal, 6)]).unwrap_err();
    assert_eq!(team_places(&goals), at(&[(6, true), (2, false)]));

    let again = teams(dir.path(), &Arc::default());
    assert_eq!(team_places(&again), at(&[(6, true), (2, false)]));
}
