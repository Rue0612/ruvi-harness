//! The plan on the project's map, its board and its timeline.

use std::collections::{BTreeSet, HashMap};

use ruvi_harnessd::config::KeysConfig;
use serde_json::Value;

use super::*;
use crate::agents_map_cards::Cards;
use crate::roadmap_cards::IMPORT;
use crate::roadmap_keep::{KEEP, Worker};
use crate::team_list::Teams;
use crate::team_map::{Scene, cards};

const ROOT: &str = "/p/ruvi";

/// A task with its number, its status, and what else it says.
fn task(number: &str, status: &str, more: Value) -> Value {
    let mut task = json!({ "id": format!("id-{number}"), "number": number,
        "name": format!("Do {number}") });
    if let Value::Object(more) = more {
        task.as_object_mut().unwrap().extend(more);
    }
    json!({ "task": task, "status": status })
}

fn plan(rows: &[Value]) -> Plan {
    Plan::new(serde_json::from_value(json!(rows)).unwrap())
}

fn agent(id: &str, state: &str, task: Option<&str>) -> OnMap {
    let agent = json!({ "id": id, "repoRoot": ROOT, "worktree": format!("/wt/{id}"),
        "state": state, "task": format!("Said to {id}"), "now": null, "planTask": task });
    serde_json::from_value(agent).unwrap()
}

/// The team `ui`, with `goals`.
fn teams(goals: &[Value]) -> Teams {
    let area = json!({ "repoRoot": ROOT, "id": "ui", "name": "Interface", "paths": ["src"],
        "place": 1 });
    serde_json::from_value(json!({ "areas": [area], "goals": goals })).unwrap()
}

fn goal(id: &str, state: &str, areas: &[&str], task: Option<&str>) -> Value {
    let areas: Vec<_> = areas
        .iter()
        .map(|id| json!({ "id": id, "place": 1 }))
        .collect();
    json!({ "id": id, "name": format!("Goal {id}"), "repoRoot": ROOT, "state": state,
        "done": 0, "total": 1, "areas": areas, "place": 2, "tasks": [], "planTask": task })
}

fn draw(plan: &Plan, teams: &Teams, agents: &[OnMap]) -> Cards {
    let scene = Scene {
        agents,
        teams,
        plan,
        others: &std::collections::BTreeMap::new(),
        needs: &HashMap::new(),
        own: Some(Path::new(ROOT)),
        keys: &KeysConfig::default(),
        new: &json!({ "id": "new" }),
    };
    cards(&scene)
}

fn titled<'a>(map: &'a Cards, title: &str) -> &'a Value {
    let mut nodes = map.nodes.iter().filter(|node| node["title"] == title);
    nodes.next().unwrap_or_else(|| panic!("no card `{title}`"))
}

fn words(node: &Value) -> Vec<String> {
    let lines = node["card"]["lines"].as_array().unwrap().iter();
    let text = |line: &Value| {
        let runs = line.as_array().unwrap().iter();
        runs.map(|run| run["text"].as_str().unwrap()).collect()
    };
    lines.map(text).collect()
}

/// The titles of the cards that have a column.
fn board(map: &Cards) -> Vec<(&str, &str)> {
    let nodes = map.nodes.iter().filter(|node| node["group"].is_string());
    let mut all: Vec<_> = nodes
        .map(|node| {
            (
                node["group"].as_str().unwrap(),
                node["title"].as_str().unwrap(),
            )
        })
        .collect();
    all.sort_unstable();
    all
}

#[test]
fn a_task_and_who_works_on_it_are_one_card() {
    let plan = plan(&[
        task("T1", "free", json!({})),
        task("T2", "waits", json!({ "needs": ["T1"] })),
        task("T3", "done", json!({})),
    ]);
    let map = draw(
        &plan,
        &teams(&[]),
        &[agent("c-1", "working", Some("id-T1"))],
    );
    let all = [("Done", "Do T3"), ("Waits", "Do T2"), ("Working", "Do T1")];
    assert_eq!(board(&map), all);
    let works = titled(&map, "Do T1");
    assert_eq!(works["card"]["label"], "T1");
    assert_eq!(works["card"]["stage"], "Now");
    assert_eq!(words(works)[0], "c-1", "it is the agent's card");
    let next = titled(&map, "Do T2");
    assert_eq!(next["card"]["after"], json!([works["id"]]));
    assert_eq!(next["card"]["stage"], "After");
    assert!(titled(&map, "Do T3")["card"]["stage"].is_null());
    let id = works["id"].as_str().unwrap();
    assert_eq!(map.tasks[id], "T1 Do T1");
}

#[test]
fn work_outside_the_plan_is_new_only_when_there_is_a_plan() {
    let work = [agent("c-1", "working", None)];
    let goals = teams(&[goal("g", "running", &["ui"], None)]);
    let some = plan(&[task("T1", "free", json!({}))]);
    let map = draw(&some, &goals, &work);
    let offers = |map: &Cards| {
        let actions = titled(map, "Said to c-1")["actions"].as_array().unwrap();
        actions.iter().any(|action| action["id"] == IMPORT)
    };
    assert!(!offers(&map));
    assert_eq!(titled(&map, "Said to c-1")["card"]["label"], "NEW");
    let label = titled(&map, "Goal g")["card"]["label"].clone();
    assert_eq!(label, "NEW GOAL");
    let map = draw(&Plan::default(), &goals, &work);
    assert_eq!(titled(&map, "Said to c-1")["card"]["label"], "");
    assert_eq!(board(&map).len(), 2, "the board shows them all the same");
    assert!(offers(&map), "a plan to start from");
}

/// The board has only the first of them.
#[test]
fn a_goal_of_two_teams_has_the_same_name_in_both() {
    let some = plan(&[task("T1", "free", json!({}))]);
    let mut goals = teams(&[goal("a", "running", &["ui", "api"], Some("id-T1"))]);
    let mut other = goals.areas[0].clone();
    other.id = "api".to_owned();
    goals.areas.push(other);
    let map = draw(&some, &goals, &[]);
    let lines = map.nodes.iter().filter(|node| node["title"] == "Goal a");
    let labels: Vec<_> = lines.map(|node| &node["card"]["label"]).collect();
    assert_eq!(labels, ["GOAL T1", "GOAL T1"]);
}

/// Also when its task left the plan.
#[test]
fn a_goal_is_one_piece_of_work_on_the_board() {
    let some = plan(&[task("T1", "free", json!({}))]);
    let goals = teams(&[
        goal("a", "running", &["ui"], Some("id-T1")),
        goal("b", "running", &["ui"], Some("gone")),
    ]);
    let map = draw(&some, &goals, &[]);
    assert_eq!(board(&map), [("Working", "Goal a"), ("Working", "Goal b")]);
    assert_eq!(titled(&map, "Goal a")["card"]["label"], "GOAL T1");
    assert_eq!(titled(&map, "Goal b")["card"]["label"], "NEW GOAL");
}

#[test]
fn tasks_are_on_the_map_of_their_team() {
    let team = || json!({ "team": "ui" });
    let some = plan(&[
        task("T1", "free", team()),
        task("T2", "review", team()),
        task("T3", "done", team()),
        task("T4", "free", json!({})),
        task("T5", "doing", team()),
    ]);
    let map = draw(
        &some,
        &teams(&[]),
        &[agent("c-1", "waiting", Some("id-T5"))],
    );
    let area = &teams(&[]).areas[0];
    let on = |title: &str| titled(&map, title)["card"]["map"].clone();
    let own = json!(crate::team_map::team_map(&area.repo_root, &area.id));
    assert_eq!(
        [on("Do T1"), on("Do T2"), on("Do T5")],
        [(); 3].map(|()| own.clone())
    );
    let rest = json!(plan_map(Path::new(ROOT)));
    assert_eq!([on("Do T3"), on("Do T4")], [(); 2].map(|()| rest.clone()));
    let team = words(titled(&map, "Interface"));
    assert!(team.iter().any(|line| line.contains("3 tasks")), "{team:?}");
    let project = &titled(&map, "ruvi")["card"];
    assert_eq!(project["status"]["text"], "1 of 5 tasks");
    let rest = words(titled(&map, "Other tasks"));
    assert_eq!(rest, [" 1 of 2", "1 can start"], "only those on its map");
    let under = |title: &str| {
        let line = titled(&map, title)["card"]["under"].clone();
        let mut nodes = map.nodes.iter();
        nodes
            .find(|node| node["id"] == line)
            .map(|n| n["title"].clone())
    };
    assert_eq!(under("Do T5"), None, "the team has no goal");
    assert_eq!(under("Do T1"), Some(json!("Other tasks")));
    assert_eq!(under("Do T4"), None);
    assert_eq!(under("Do T3"), Some(json!("Done")));
    let first = map.first.as_deref();
    assert_eq!(first, titled(&map, "Interface")["id"].as_str());
}

/// Ruvi refuses a map with more cards, or with one that is there twice.
#[test]
fn the_largest_plan_keeps_what_is_left_to_do() {
    let status = |n: usize| if n < 100 { "done" } else { "free" };
    let rows: Vec<_> = (0..600)
        .map(|n| task(&format!("T{n}"), status(n), json!({})))
        .collect();
    let map = draw(&plan(&rows), &teams(&[]), &[]);
    assert_eq!(map.nodes.len(), 512);
    let ids: BTreeSet<_> = map.nodes.iter().map(|node| node["id"].as_str()).collect();
    assert_eq!(ids.len(), map.nodes.len());
    let left = board(&map)
        .iter()
        .filter(|(at, _)| *at == "Can start")
        .count();
    assert_eq!(left, 500);
    let said = map.summary.iter().any(|run| run["text"] == "92 not shown");
    assert!(said, "{:?}", map.summary);
}

#[test]
fn a_long_number_stays_within_what_ruvi_takes() {
    let long = "N".repeat(40);
    let map = draw(&plan(&[task(&long, "free", json!({}))]), &teams(&[]), &[]);
    let label = titled(&map, &format!("Do {long}"))["card"]["label"].clone();
    assert_eq!(label.as_str().unwrap().chars().count(), MAX_LABEL);
}

/// A plan written by hand may have such an id, or none.
#[test]
fn a_task_without_an_id_never_has_the_card_of_another() {
    let plan = plan(&[
        task("T1", "free", json!({ "id": "1" })),
        task("T2", "free", json!({ "id": null })),
    ]);
    let map = draw(&plan, &teams(&[]), &[]);
    assert_ne!(titled(&map, "Do T1")["id"], titled(&map, "Do T2")["id"]);
}

fn keeps(node: &Value) -> Option<&str> {
    let actions = node["actions"].as_array().unwrap();
    let keep = actions.iter().find(|action| action["id"] == KEEP)?;
    assert_eq!(keep["key"], "K");
    keep["label"].as_str()
}

#[test]
fn only_a_card_that_someone_works_on_changes_its_task() {
    let plan = plan(&[
        task("T1", "doing", json!({})),
        task("T2", "free", json!({})),
        task("T3", "done", json!({})),
    ]);
    let agents = [
        agent("c-1", "working", Some("id-T1")),
        agent("c-2", "working", None),
    ];
    let goals = teams(&[goal("g", "running", &["ui"], None)]);
    let map = draw(&plan, &goals, &agents);
    assert_eq!(keeps(titled(&map, "Do T1")), Some("change its task"));
    assert_eq!(keeps(titled(&map, "Said to c-2")), Some("keep in the plan"));
    assert_eq!(keeps(titled(&map, "Do T2")), None);

    let its = |title: &str| {
        let id = titled(&map, title)["id"].as_str().unwrap();
        &map.keeps.works[id]
    };
    assert_eq!(its("Do T1").task.as_deref(), Some("id-T1"));
    let new = its("Said to c-2");
    assert_eq!(new.worker, Worker::Agent("c-2".to_owned()));
    assert_eq!(new.name.as_deref(), Some("Said to c-2"));
    assert_eq!(new.team, None);
    let team = its("Goal g");
    assert_eq!(team.worker, Worker::Goal("g".to_owned()));
    assert_eq!(
        team.team.as_deref(),
        Some("ui"),
        "it is the goal's only team"
    );

    let free: Vec<_> = map.keeps.free.iter().map(|task| &*task.id).collect();
    assert_eq!(free, ["id-T2"], "nobody works on it, and it is not done");
}
