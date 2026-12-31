//! The folders of the timeline.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use ruvi_harnessd::config::KeysConfig;
use serde_json::{Value, json};

use super::*;
use crate::agents_map_cards::{Cards, OnMap};
use crate::roadmap_cards::Plan;
use crate::team_list::Teams;
use crate::team_map::{Scene, cards};
use crate::team_places::Places;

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
        elsewhere: &BTreeSet::new(),
        needs: &HashMap::new(),
        own: Some(Path::new(ROOT)),
        keys: &KeysConfig::default(),
        new: &json!({ "id": "new" }),
    };
    cards(&scene, &mut Places::default())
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
        let last = words(lines.last().unwrap());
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
}

#[test]
fn a_plan_without_versions_has_no_folders() {
    let map = draw(&plan(&[("a", "free", None)]), &[]);
    assert_eq!(map.folders, [""; 0]);
    let task = map.nodes.iter().find(|node| node["title"] == "a");
    assert!(task.unwrap()["card"]["folder"].is_null());
}

/// Ruvi refuses more folders, longer names and more cards.
#[test]
fn many_versions_stay_within_what_ruvi_takes() {
    let stages: Vec<_> = (0..600).map(|n| format!("{n}{}", "v".repeat(40))).collect();
    let tasks = stages
        .iter()
        .map(|stage| (&**stage, "free", Some(&**stage)));
    let map = draw(&plan(&tasks.collect::<Vec<_>>()), &[]);
    assert_eq!(map.folders.len(), MAX_FOLDERS);
    assert_eq!(map.nodes.len(), 512);
    let said = folders(&map);
    assert!(said.iter().all(|[name, ..]| name.chars().count() <= 24));
    assert_eq!(said[MAX_FOLDERS - 1][..2], [OTHER, "0 of 569"]);
}
