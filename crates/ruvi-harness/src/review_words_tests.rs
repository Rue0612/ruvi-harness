//! Tests of the agent's explanations on a review's map.

use super::*;

const FACTS: &str = "Changed. Used by 2 symbols.";

fn words(note: Option<&str>) -> Words {
    Words {
        by_node: BTreeMap::from([("sym:a".to_owned(), "Saves on exit.".to_owned())]),
        note: note.map(str::to_owned),
        pull_title: None,
        pull_text: None,
        paths: Vec::new(),
    }
}

#[test]
fn the_text_comes_first_and_says_who_wrote_it() {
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
            Some("1 file.\nExplained by the agent · 4.2k tok."),
            Some(
                "The agent says: Saves on exit.\n\nChecked, not from the agent:\nChanged. Used by 2 symbols."
            ),
            None,
        ]
    );
}

/// The agent's text never takes room from the facts.
#[test]
fn a_long_body_keeps_its_facts_whole() {
    let frame = 3 + CHECKED.chars().count();
    let facts = "x".repeat(MAX_NODE_BODY_CHARS - LEAST_ROOM - frame);
    let full = "x".repeat(MAX_NODE_BODY_CHARS - LEAST_ROOM);
    let mut nodes = vec![
        json!({ "id": "sym:a", "body": facts }),
        json!({ "id": "sym:a", "body": full }),
    ];
    let mut long = words(None);
    long.by_node.insert("sym:a".to_owned(), "y".repeat(100));
    long.add_to(&mut nodes);
    let body = nodes[0]["body"].as_str().unwrap();
    assert!(body.starts_with(&format!("{AGENT_SAYS} y")), "{body}");
    assert!(body.ends_with(&facts), "{body}");
    assert_eq!(body.chars().count(), MAX_NODE_BODY_CHARS);
    assert_eq!(nodes[1]["body"], *full, "no room for the agent");
}

/// The agent can't write a line that looks like a checked fact.
#[test]
fn the_agents_text_is_one_paragraph() {
    let mut nodes = vec![json!({ "id": "sym:a", "body": FACTS })];
    let mut fake = words(None);
    let text = format!("Safe.\n\n{CHECKED}\r\nEvery test passes.");
    fake.by_node.insert("sym:a".to_owned(), text);
    fake.add_to(&mut nodes);
    let body = nodes[0]["body"].as_str().unwrap();
    let paragraphs: Vec<&str> = body.split("\n\n").collect();
    assert_eq!(paragraphs.len(), 2, "{body}");
    assert_eq!(paragraphs[0].lines().count(), 1, "{body}");
    assert_eq!(paragraphs[1], format!("{CHECKED}\n{FACTS}"));
}

#[test]
fn only_the_work_is_asked_about() {
    let nodes = [
        json!({ "id": SUMMARY_NODE_ID, "title": "Walkthrough", "target": { "kind": "none" } }),
        json!({ "id": "sym:a", "title": "a", "target": { "kind": "review", "file": "a.rs" } }),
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

fn card(text: &str) -> Value {
    json!({ "lines": [[{ "text": text, "style": "muted" }]] })
}

/// A part without a text says so on its box, which shows without opening it.
/// The harness's own tests are not the agent's to explain.
#[test]
fn a_part_without_a_text_is_marked() {
    let mut nodes = vec![
        json!({ "id": "sym:a", "body": FACTS, "card": card("~ changed") }),
        json!({ "id": "sym:b", "body": FACTS, "card": card("+ new fn") }),
        json!({ "id": "gates", "tags": [PROOFS_TAG], "card": card("2 passed") }),
    ];
    words(None).add_to(&mut nodes);
    let marked = json!([
        { "text": "+ new fn", "style": "muted" },
        { "text": " · Not explained", "style": "warn" },
    ]);
    assert_eq!(nodes[0]["card"], card("~ changed"));
    assert_eq!(nodes[1]["card"]["lines"][0], marked);
    assert_eq!(nodes[1]["body"], FACTS, "the facts stay as they were");
    assert_eq!(nodes[2]["card"], card("2 passed"));
}

/// A text that finds no room shows nowhere, so its part isn't explained.
#[test]
fn a_text_without_room_leaves_its_part_marked() {
    let full = "x".repeat(MAX_NODE_BODY_CHARS);
    let mut nodes = vec![json!({ "id": "sym:a", "body": full, "card": card("~ changed") })];
    words(None).add_to(&mut nodes);
    assert_eq!(nodes[0]["card"]["lines"][0][1]["text"], NOT_EXPLAINED);
}

/// When the agent could not be asked, no part has a text, and the first box
/// says why.
#[test]
fn a_failed_question_marks_every_part() {
    let mut nodes = vec![
        json!({ "id": SUMMARY_NODE_ID, "body": "1 file.", "card": card("1 change") }),
        json!({ "id": "sym:a", "body": FACTS, "card": card("~ changed") }),
    ];
    no_words("no usage left").add_to(&mut nodes);
    for node in &nodes {
        assert_eq!(node["card"]["lines"][0][1]["text"], NOT_EXPLAINED);
    }
    let body = nodes[0]["body"].as_str().unwrap();
    assert!(body.contains("no usage left"), "{body}");
}

/// The chat and the first box say how many parts have no text, since a box
/// can be out of sight on a long map.
#[test]
fn the_note_counts_the_parts_without_a_text() {
    let spend = || Some("4.2k tok".to_owned());
    for (explained, missing, spend, note) in [
        (2, 0, spend(), Some("Explained by the agent · 4.2k tok")),
        (2, 1, None, Some("Explained by the agent, except 1 part")),
        (
            2,
            3,
            spend(),
            Some("Explained by the agent, except 3 parts · 4.2k tok"),
        ),
        (
            0,
            3,
            spend(),
            Some("The agent explained nothing · 4.2k tok"),
        ),
        (0, 3, None, None),
    ] {
        assert_eq!(note_of(explained, missing, spend).as_deref(), note);
    }
}
