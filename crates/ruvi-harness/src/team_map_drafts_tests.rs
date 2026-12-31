//! What the cards of a plan say before and after the user reads it.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::*;
use crate::agents_map_cards::Cards;
use crate::team_list::Teams;
use crate::team_map::{Scene, cards};
use crate::team_places::Places;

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
    cards(&scene, &mut Places::default())
}

/// The status and the lines of the card with this label and `text` in it.
fn says(map: &Cards, label: &str, text: &str) -> Vec<String> {
    let words = |line: &Value| -> String {
        let runs = line.as_array().unwrap().iter();
        runs.map(|run| run["text"].as_str().unwrap()).collect()
    };
    let inside = map.nodes.iter().filter(|n| !n["card"]["map"].is_null());
    let mut said = inside
        .filter(|node| node["card"]["label"] == label)
        .map(|node| {
            let lines = node["card"]["lines"].as_array().unwrap().iter().map(words);
            let mut said = vec![node["title"].as_str().unwrap().to_owned()];
            said.extend(node["card"]["status"]["text"].as_str().map(str::to_owned));
            said.extend(lines);
            said
        });
    said.find(|said| said.iter().any(|line| line.contains(text)))
        .unwrap_or_default()
}

#[test]
fn a_plan_says_what_is_not_read_yet() {
    let mut teams = teams();
    let before = map(&teams);
    assert_eq!(
        says(&before, "AGENT", "ask"),
        [
            "none yet",
            "draft",
            "Task: ask",
            "Changes: lsp/cache.rs +1",
            "Gives: HintList"
        ]
    );
    assert_eq!(says(&before, "AGENT", "keep")[1], "changed");
    assert_eq!(
        says(&before, "GOAL", "Inline"),
        [
            "Inline hints",
            "2 tasks",
            "1 changed, not read",
            "Needs you: your yes"
        ]
    );
    assert_eq!(says(&before, "GONE", "old"), ["old", "Now in keep"]);
    assert!(
        says(&before, "GONE", "older").is_empty(),
        "keep has its place"
    );

    teams.mark(&HashSet::from(["h-ask", "h-keep", "p"].map(str::to_owned)));
    let after = map(&teams);
    assert_eq!(says(&after, "AGENT", "ask")[1], "✓ read");
    assert_eq!(says(&after, "GOAL", "Inline")[2], "all read");
    assert_eq!(says(&after, "GONE", "old"), [""; 0]);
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
