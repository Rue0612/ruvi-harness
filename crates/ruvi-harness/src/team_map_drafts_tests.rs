//! What the cards of a plan say before and after the user reads it.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::*;
use crate::agents_map_cards::Cards;
use crate::team_list::Teams;
use crate::team_map::{Scene, cards};

/// Longest text of an action that Ruvi takes, in characters.
const MAX_ACTION: usize = 48;

fn teams() -> Teams {
    let task = |id: &str, place: u32, changed: bool| {
        json!({ "id": id, "goal": "g", "state": "draft", "place": place,
            "owns": ["src/lsp/cache.rs", "src/b.rs"], "provides": ["HintList"],
            "hash": format!("h-{id}"), "changed": changed })
    };
    let gone = json!([{ "id": "old", "place": 3, "into": "keep" },
        { "id": "older", "place": 2, "into": null }]);
    let goal = json!({ "id": "goal-1", "name": "Inline hints", "repoRoot": "/p",
        "state": "draft", "done": 0, "place": 1, "by": "c-1", "hash": "h",
        "pageHash": "p", "canUndo": true, "gone": gone,
        "tasks": [task("ask", 1, false), task("keep", 2, true)] });
    serde_json::from_value(json!({ "goals": [goal] })).unwrap()
}

fn map(teams: &Teams) -> Cards {
    let scene = Scene {
        agents: &[],
        teams,
        plan: &crate::roadmap_cards::Plan::default(),
        elsewhere: &std::collections::BTreeSet::new(),
        needs: &HashMap::new(),
        own: Some(Path::new("/p")),
        keys: &KeysConfig::default(),
        new: &json!({ "id": "new" }),
    };
    cards(&scene)
}

fn plan(map: &Cards) -> &Value {
    let mut nodes = map.nodes.iter();
    nodes.find(|node| node["card"]["label"] == "GOAL").unwrap()
}

/// The words of the lines of the plan's card.
fn lines(map: &Cards) -> Vec<String> {
    let words = |line: &Value| -> String {
        let runs = line.as_array().unwrap().iter();
        runs.map(|run| run["text"].as_str().unwrap()).collect()
    };
    let lines = plan(map)["card"]["lines"].as_array().unwrap().iter();
    lines.map(words).collect()
}

/// What its menu shows of its tasks.
fn steps(map: &Cards) -> Vec<&str> {
    map.steps[plan(map)["id"].as_str().unwrap()]
        .lines()
        .collect()
}

#[test]
fn a_plan_says_what_is_not_read_yet() {
    let mut teams = teams();
    let before = map(&teams);
    assert_eq!(plan(&before)["card"]["status"]["text"], "▲ plan needs you");
    let said = ["2 tasks", "1 changed, not read", "Needs you: your yes"];
    assert_eq!(lines(&before), said);
    let all = [
        "Inline hints",
        "draft: ask. Changes: lsp/cache.rs +1",
        "changed: keep. Changes: lsp/cache.rs +1",
        "gone: old. Now in keep",
        "gone: older. Not in the plan any more",
    ];
    assert_eq!(steps(&before), all);
    assert_eq!(before.nodes.len(), 2, "its tasks have no cards yet");

    teams.mark(&HashSet::from(["h-ask", "h-keep", "p"].map(str::to_owned)));
    let after = map(&teams);
    assert_eq!(lines(&after)[1], "all read");
    assert_eq!(steps(&after)[1], "✓ read: ask. Changes: lsp/cache.rs +1");
    assert_eq!(steps(&after).len(), 3, "what is gone is no news then");
}

/// Ruvi refuses the whole map for one text that is too long.
#[test]
fn every_action_of_a_plan_fits() {
    let map = map(&teams());
    let actions = map
        .nodes
        .iter()
        .flat_map(|n| n["actions"].as_array().unwrap());
    let mut ids = HashSet::new();
    for action in actions {
        ids.extend(action["id"].as_str());
        for field in ["label", "placeholder", "section"] {
            let text = action[field].as_str().unwrap_or_default();
            assert!(text.chars().count() <= MAX_ACTION, "{text}");
        }
    }
    for id in [PLAN, START, EDIT, ASK, UNDO, REFUSE] {
        assert!(ids.contains(id), "{id}");
    }
}
