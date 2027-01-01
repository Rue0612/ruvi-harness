//! The folders of the timeline.

use std::collections::HashMap;
use std::path::Path;

use ruvi_harnessd::config::KeysConfig;
use serde_json::{Value, json};

use super::*;
use crate::agents_map_cards::{Cards, OnMap};
use crate::roadmap_cards::Plan;
use crate::team_list::Teams;
use crate::team_map::{Scene, cards};

const ROOT: &str = "/p/ruvi";

fn plan(tasks: &[(&str, &str, Option<&str>)]) -> Plan {
    let row = |(name, status, stage): &(&str, &str, Option<&str>)| json!({ "task": { "id": name, "name": name, "stage": stage }, "status": status });
    let rows: Vec<_> = tasks.iter().map(row).collect();
    Plan::new(serde_json::from_value(json!(rows)).unwrap())
}

fn agent(id: &str, state: &str, task: Option<&str>) -> OnMap {
    let agent = json!({ "id": id, "repoRoot": ROOT, "worktree": format!("/wt/{id}"),
        "state": state, "task": format!("Said to {id}"), "now": null, "planTask": task });
    serde_json::from_value(agent).unwrap()
}

fn draw(plan: &Plan, agents: &[OnMap]) -> Cards {
    let scene = Scene {
        agents,
        teams: &Teams::default(),
        plan,
        others: &std::collections::BTreeMap::new(),
        needs: &HashMap::new(),
        own: Some(Path::new(ROOT)),
        keys: &KeysConfig::default(),
        new: &json!({ "id": "new" }),
    };
    cards(&scene)
}

fn node<'a>(map: &'a Cards, id: &str) -> &'a Value {
    map.nodes.iter().find(|node| node["id"] == id).unwrap()
}

/// The name of each folder, its title and the words of its last line.
fn folders(map: &Cards) -> Vec<[String; 3]> {
    let word = |value: &Value| value.as_str().unwrap().to_owned();
    let words = |line: &Value| {
        let runs = line.as_array().unwrap().iter();
        runs.map(|run| word(&run["text"])).collect::<String>()
    };
    let one = |id: &String| {
        let node = node(map, id);
        let lines = node["card"]["lines"].as_array().unwrap();
        let last = lines.last().map(words).unwrap_or_default();
        [word(&node["card"]["label"]), word(&node["title"]), last]
    };
    map.folders.iter().map(one).collect()
}

fn folder_of<'a>(map: &'a Cards, title: &str) -> &'a str {
    let node = map.nodes.iter().find(|node| node["title"] == title);
    let folder = node.unwrap()["card"]["folder"].as_str().unwrap();
    node_label(map, folder)
}

fn node_label<'a>(map: &'a Cards, id: &str) -> &'a str {
    node(map, id)["card"]["label"].as_str().unwrap()
}

#[test]
fn each_version_is_a_folder_in_the_order_of_the_plan() {
    let plan = plan(&[
        ("a", "done", Some("v0")),
        ("b", "doing", Some("v1")),
        ("c", "free", Some("v1")),
        ("d", "done", Some("v1")),
        ("e", "free", Some("v2")),
    ]);
    let map = draw(&plan, &[agent("c-1", "waiting", Some("c"))]);
    let all = [
        ["v0", "1 of 1", "✓ done"],
        ["v1", "1 of 3", "▲ 1  ● 1"],
        ["v2", "0 of 1", "not yet"],
    ];
    assert_eq!(folders(&map), all.map(|folder| folder.map(str::to_owned)));
    assert_eq!(folder_of(&map, "a"), "v0");
    assert_eq!(folder_of(&map, "c"), "v1", "also on the card of its agent");
    // What adds keys to the cards of the map expects a list in each.
    assert_eq!(node(&map, &map.folders[0])["actions"], json!([]));
    let next = json!([map.folders[0], map.folders[1]]);
    let line = |edge: &Value| json!([edge["from"], edge["to"]]) == next;
    assert!(map.edges.iter().any(line), "one comes after the other");
}

#[test]
fn what_has_no_version_is_in_a_folder_at_the_end() {
    let plan = plan(&[("a", "free", None), ("b", "free", Some("v1"))]);
    let map = draw(&plan, &[agent("c-1", "working", None)]);
    let all = [["v1", "0 of 1", "not yet"], [OTHER, "0 of 2", "● 1"]];
    assert_eq!(folders(&map), all.map(|folder| folder.map(str::to_owned)));
    assert_eq!(folder_of(&map, "a"), OTHER);
    assert_eq!(folder_of(&map, "Said to c-1"), OTHER);
    let lone = map.nodes.iter().find(|node| node["title"] == "Said to c-1");
    let place = &lone.unwrap()["card"]["place"];
    assert!(!place.is_null(), "else it is only on the timeline");
}

#[test]
fn a_plan_without_versions_has_no_folders() {
    let map = draw(&plan(&[("a", "free", None)]), &[]);
    assert_eq!(map.folders, [""; 0]);
    let task = map.nodes.iter().find(|node| node["title"] == "a");
    assert!(task.unwrap()["card"]["folder"].is_null());
}

fn decision(number: &str, title: &str) -> Value {
    json!({ "number": number, "title": title, "path": format!("docs/decisions/{number}-x.md") })
}

fn decided(plan: Plan, decisions: &[Value], more: usize) -> Plan {
    let said = json!({ "decisions": decisions, "more": more });
    plan.with(serde_json::from_value(said).unwrap())
}

#[test]
fn decisions_are_a_folder_apart_with_the_versions_that_follow_them() {
    let rows = json!([
        { "task": { "id": "a", "name": "a", "stage": "v1", "adr": "0002" }, "status": "free" },
        { "task": { "id": "b", "name": "b", "stage": "v2", "adr": "0002" }, "status": "free" },
        { "task": { "id": "c", "name": "c", "stage": "v2", "adr": "0009" }, "status": "free" },
    ]);
    let plan = Plan::new(serde_json::from_value(rows).unwrap());
    let all = [decision("0002", "One tab"), decision("0001", "First")];
    let map = draw(&decided(plan, &all, 1), &[]);
    let last = node(&map, map.folders.last().unwrap());
    assert_eq!(last["card"]["label"], DECISIONS);
    assert_eq!(last["title"], "3 ADRs");
    let is_joined = |edge: &Value| edge["to"] == last["id"];
    assert!(!map.edges.iter().any(is_joined), "it is no version");

    let two = map.nodes.iter().find(|node| node["title"] == "One tab");
    let two = two.unwrap();
    assert_eq!(two["card"]["folder"], last["id"]);
    assert_eq!(two["card"]["label"], "0002");
    assert_eq!(two["card"]["status"]["text"], "v1, v2");
    let id = two["id"].as_str().unwrap();
    assert_eq!(
        map.decisions[id],
        Path::new("/p/ruvi/docs/decisions/0002-x.md")
    );
    let says = |title: &str| {
        let node = map.nodes.iter().find(|node| node["title"] == title);
        node.unwrap()["card"]["lines"][0][1]["text"].clone()
    };
    assert_eq!(says("a"), "ADR 0002");
    assert_eq!(says("c"), "ADR 0009", "also when there is no file for it");
}

#[test]
fn decisions_beside_a_plan_without_versions() {
    let one = [decision("0001", "First")];
    let map = draw(&decided(plan(&[("a", "free", None)]), &one, 0), &[]);
    let names: Vec<_> = map.folders.iter().map(|id| node_label(&map, id)).collect();
    assert_eq!(names, [TASKS, DECISIONS]);
    let map = draw(
        &decided(plan(&[]), &one, 0),
        &[agent("c-1", "working", None)],
    );
    assert_eq!(
        map.folders, [""; 0],
        "without a plan there is no timeline of it"
    );
}

/// Tasks go first, and the folder counts what is not shown.
#[test]
fn many_decisions_take_only_the_room_that_is_left() {
    let names: Vec<_> = (0..300).map(|n| format!("t{n}")).collect();
    let tasks: Vec<_> = names
        .iter()
        .map(|name| (&**name, "free", Some("v1")))
        .collect();
    let all: Vec<_> = (0..500)
        .map(|n| decision(&format!("{n:04}"), "It"))
        .collect();
    let map = draw(&decided(plan(&tasks), &all, 5), &[]);
    assert_eq!(map.nodes.len(), 512);
    let last = node(&map, map.folders.last().unwrap());
    assert_eq!(last["title"], "505 ADRs");
    let shown = map.decisions.len();
    assert_eq!(
        last["card"]["lines"][0][0]["text"],
        format!("{shown} shown")
    );
}

/// Ruvi refuses more folders, longer names and more cards.
#[test]
fn many_versions_stay_within_what_ruvi_takes() {
    let stages: Vec<_> = (0..600).map(|n| format!("{n}{}", "v".repeat(40))).collect();
    let tasks = stages
        .iter()
        .map(|stage| (&**stage, "free", Some(&**stage)));
    let plan = plan(&tasks.collect::<Vec<_>>());
    let map = draw(&decided(plan, &[decision("0001", "First")], 0), &[]);
    assert_eq!(map.folders.len(), MAX_FOLDERS);
    assert_eq!(map.nodes.len(), 512);
    let said = folders(&map);
    assert!(said.iter().all(|[name, ..]| name.chars().count() <= 24));
    assert_eq!(said[MAX_FOLDERS - 2][..2], [OTHER, "0 of 570"]);
}
