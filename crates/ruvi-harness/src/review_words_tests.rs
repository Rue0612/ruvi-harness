//! Tests of the agent's explanations on a review's map.

use super::*;

const FACTS: &str = "Changed. Used by 2 symbols.";

fn words(note: Option<&str>) -> Words {
    Words {
        by_node: BTreeMap::from([("sym:a".to_owned(), "Saves on exit.".to_owned())]),
        note: note.map(str::to_owned),
    }
}

#[test]
fn the_facts_stay_first_and_the_text_says_who_wrote_it() {
    let mut nodes = vec![
        json!({ "id": SUMMARY_NODE_ID, "body": "1 file." }),
        json!({ "id": "sym:a", "body": FACTS }),
        json!({ "id": "sym:b" }),
    ];
    words(Some("Explained by the agent · 4.2k tok")).add_to(&mut nodes);
    let bodies: Vec<_> = nodes.iter().map(|node| node["body"].as_str()).collect();
    assert_eq!(
        bodies,
        [
            Some("1 file. Explained by the agent · 4.2k tok."),
            Some("Changed. Used by 2 symbols. The agent says: Saves on exit."),
            None,
        ]
    );
}

/// The agent's text never takes room from the facts.
#[test]
fn a_long_body_keeps_its_facts_whole() {
    let facts = "x".repeat(MAX_NODE_BODY_CHARS - LEAST_ROOM - 1);
    let full = "x".repeat(MAX_NODE_BODY_CHARS - LEAST_ROOM);
    let mut nodes = vec![
        json!({ "id": "sym:a", "body": facts }),
        json!({ "id": "sym:a", "body": full }),
    ];
    let mut long = words(None);
    long.by_node.insert("sym:a".to_owned(), "y".repeat(100));
    long.add_to(&mut nodes);
    let body = nodes[0]["body"].as_str().unwrap();
    assert!(body.starts_with(&format!("{facts} {AGENT_SAYS} y")));
    assert_eq!(body.chars().count(), MAX_NODE_BODY_CHARS);
    assert_eq!(nodes[1]["body"], *full);
}

#[test]
fn only_the_work_is_asked_about() {
    let nodes = [
        json!({ "id": SUMMARY_NODE_ID, "title": "Walkthrough", "target": { "kind": "none" } }),
        json!({ "id": "sym:a", "title": "a", "target": { "kind": "review", "file": "a.rs" } }),
        json!({ "id": MUTATE_NODE_ID, "title": "Test the tests" }),
        json!({ "id": "gates", "title": "Checks", "tags": [PROOFS_TAG] }),
    ];
    assert_eq!(
        questions(&nodes),
        [
            json!({ "id": SUMMARY_NODE_ID, "title": "Walkthrough", "path": null }),
            json!({ "id": "sym:a", "title": "a", "path": "a.rs" }),
        ]
    );
}
