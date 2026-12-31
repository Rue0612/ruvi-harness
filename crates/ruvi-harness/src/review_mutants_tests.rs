use std::io::{BufRead, BufReader};

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use ruvi_harnessd::walkthrough::MAX_NODE_BODY_CHARS;
use serde_json::json;

use super::*;

fn target() -> Target {
    Target {
        id: "a-1".to_owned(),
        project_root: ".".into(),
        socket: std::path::Path::new("daemon.sock").into(),
    }
}

fn function(id: &str) -> Value {
    json!({ "id": id, "body": "Changed.", "kind": "explain", "tags": ["changed"],
            "card": { "lines": [[{ "text": "~ changed", "style": "warn" }]] } })
}

/// An open walkthrough of two functions, with id 1.
fn open() -> Mutations {
    let mutations = Mutations::default();
    let flow = json!({
        "nodes": [{ "id": SUMMARY_NODE_ID, "body": "All of it." }, function("sym:a"), function("sym:b")],
        "actions": [{ "id": MUTATE_ACTION_ID, "key": "t" }],
    });
    mutations.opened(&json!(1), &target(), ("b", "h"), &flow);
    mutations
}

fn node<'a>(update: &'a Value, id: &str) -> &'a Value {
    let mut nodes = update["upsertNodes"].as_array().unwrap().iter();
    nodes.find(|n| n["id"] == id).unwrap()
}

fn both() -> Value {
    json!({
        "results": [
            { "node": "sym:a", "sentence": "No test notices.", "risk": true, "caught": false },
            { "node": "sym:b", "sentence": "A test fails.", "risk": false, "caught": true },
        ],
        "summary": "Broke 2.",
        "errors": ["cargo could not start."],
    })
}

#[test]
fn each_function_says_its_result_and_the_first_box_the_rest() {
    let ended = open().ended(&json!(1), both()).unwrap();

    let a = node(&ended, "sym:a");
    assert_eq!(a["body"], "Changed.\nNo test notices.");
    assert_eq!(a["kind"], "risk");
    assert_eq!(a["tags"], json!(["changed", "risk"]));
    assert_eq!(a["card"]["lines"][0][1]["text"], " · no test notices");
    let b = node(&ended, "sym:b");
    assert_eq!(b["kind"], "explain");
    assert_eq!(b["card"]["lines"][0][1]["text"], " · tests protect it");
    let first = node(&ended, SUMMARY_NODE_ID);
    assert_eq!(first["body"], "All of it.\nBroke 2. cargo could not start.");
    assert_eq!(ended["actions"][0]["hint"], MUTATE_HINT);
    assert_eq!(ended["actions"][0]["key"], "t");
}

#[test]
fn another_run_replaces_what_the_one_before_said() {
    let mutations = open();
    let _ = mutations.ended(&json!(1), both()).unwrap();
    let ended = mutations
        .ended(&json!(1), json!({ "errors": ["No."] }))
        .unwrap();

    assert_eq!(node(&ended, "sym:a"), &function("sym:a"));
    assert_eq!(node(&ended, SUMMARY_NODE_ID)["body"], "All of it.\nNo.");
    assert_eq!(ended["actions"][0]["hint"], NOTHING_HINT);
}

/// What else the map offers stays while and after the tests are tested.
#[test]
fn a_run_keeps_the_other_action_of_the_map() {
    let (mutations, retry) = (
        open(),
        json!({ "id": "proof-retry", "label": "Retry", "key": "r" }),
    );
    let ids = |actions: &Value| -> Vec<String> {
        let actions = actions.as_array().unwrap().iter();
        actions
            .map(|a| a["id"].as_str().unwrap().to_owned())
            .collect()
    };

    let offered = mutations.offering(&json!(1), Some(retry.clone()));
    assert_eq!(ids(&offered), [MUTATE_ACTION_ID, "proof-retry"]);
    let ended = mutations.ended(&json!(1), both()).unwrap();
    assert_eq!(ids(&ended["actions"]), [MUTATE_ACTION_ID, "proof-retry"]);
    let offered = mutations.offering(&json!(1), None);
    assert_eq!(ids(&offered), [MUTATE_ACTION_ID]);
    assert_eq!(offered[0]["hint"], MUTATE_HINT);

    let alone = mutations.offering(&json!(2), Some(retry));
    assert_eq!(ids(&alone), ["proof-retry"]);
    assert_eq!(alone[0]["hint"], "retry", "as the bar writes the others");
}

/// The agent's explanations can come after the results.
#[test]
fn a_node_that_changes_later_keeps_its_result() {
    let mutations = open();
    let _ = mutations.ended(&json!(1), both()).unwrap();
    let mut explained = function("sym:a");
    explained["body"] = json!("The agent says: Why.\n\nChecked:\nChanged.");
    let other = json!({ "id": "file:b" });

    let shown = mutations.changed(&json!(1), vec![explained, other.clone()]);

    let body = "The agent says: Why.\n\nChecked:\nChanged.\nNo test notices.";
    assert_eq!(shown[0]["body"], body);
    assert_eq!(shown[0]["card"]["lines"][0].as_array().unwrap().len(), 2);
    assert_eq!(shown[1], other);
}

#[test]
fn a_full_box_cuts_the_agents_words_and_not_the_result() {
    let words = "w".repeat(MAX_NODE_BODY_CHARS);
    let body = with_fact(&format!("{words}\n\nChecked:\nOne."), "No test notices.");
    assert_eq!(body.chars().count(), MAX_NODE_BODY_CHARS);
    assert!(body.ends_with("\n\nChecked:\nOne.\nNo test notices."));
}

#[test]
fn only_a_map_with_the_key_is_kept_and_closing_drops_it() {
    let mutations = open();
    let without = json!({ "nodes": [function("sym:a")], "actions": [] });
    mutations.opened(&json!(2), &target(), ("b", "h"), &without);
    let kept: Vec<String> = mutations.lock().keys().cloned().collect();
    assert_eq!(kept, ["1"]);

    mutations.closed(&json!({ "flow": 1 }));
    assert!(mutations.lock().is_empty());
    assert!(mutations.ended(&json!(1), both()).is_none());
}

/// Without the map no one can read what the run finds.
#[tokio::test]
async fn closing_the_map_stops_its_run() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join(DEFAULT_SOCKET_NAME);
    let listener = DaemonSocket::bind(&socket).unwrap();
    let mutations = open();
    {
        let mut open = mutations.lock();
        let open = open.get_mut("1").unwrap();
        open.target.socket = socket.into();
        open.running = Some("r-1".to_owned());
    }

    mutations.closed(&json!({ "flow": 1 }));

    let asked = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        let stream = listener.accept().unwrap();
        BufReader::new(stream).read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    });
    let asked = asked.await.unwrap();
    assert_eq!(asked["method"], "review/proofs_stop");
    assert_eq!(asked["params"], json!({ "run": "r-1" }));
}
