use std::io::{BufRead, BufReader};

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use ruvi_harnessd::walkthrough::MAX_NODE_BODY_CHARS;
use serde_json::json;

use super::*;
use crate::review_words::with_fact;
use ruvi_harnessd::walkthrough::{MUTATE_HINT, SUMMARY_NODE_ID};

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
fn open() -> Checks {
    let checks = Checks::default();
    let flow = json!({
        "nodes": [{ "id": SUMMARY_NODE_ID, "body": "All of it." }, function("sym:a"), function("sym:b")],
        "actions": [{ "id": MUTATE_ACTION_ID, "key": "t" }],
    });
    checks.opened(&json!(1), &target(), ("b", "h"), &flow);
    checks
}

/// A mutation run answers `answer`.
fn ended(checks: &Checks, answer: Value) -> Option<Value> {
    checks.change(&json!(1), |open| open.mutants = Some(answer))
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
    let ended = ended(&open(), both()).unwrap();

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
    let checks = open();
    let _ = ended(&checks, both()).unwrap();
    let ended = ended(&checks, json!({ "errors": ["No."] })).unwrap();

    assert_eq!(node(&ended, "sym:a"), &function("sym:a"));
    assert_eq!(node(&ended, SUMMARY_NODE_ID)["body"], "All of it.\nNo.");
    assert_eq!(
        ended["actions"][0]["hint"],
        "test the tests (nothing ran: see the first box)"
    );
}

/// What else the map offers stays while and after the tests are tested.
#[test]
fn a_run_keeps_the_other_action_of_the_map() {
    let (checks, retry) = (
        open(),
        json!({ "id": "proof-retry", "label": "Retry", "key": "r" }),
    );
    let ids = |actions: &Value| -> Vec<String> {
        let actions = actions.as_array().unwrap().iter();
        actions
            .map(|a| a["id"].as_str().unwrap().to_owned())
            .collect()
    };

    let offered = checks.offering(&json!(1), Some(retry.clone()));
    assert_eq!(ids(&offered), [MUTATE_ACTION_ID, "proof-retry"]);
    let ended = ended(&checks, both()).unwrap();
    assert_eq!(ids(&ended["actions"]), [MUTATE_ACTION_ID, "proof-retry"]);
    let offered = checks.offering(&json!(1), None);
    assert_eq!(ids(&offered), [MUTATE_ACTION_ID]);
    assert_eq!(offered[0]["hint"], MUTATE_HINT);

    let alone = checks.offering(&json!(2), Some(retry));
    assert_eq!(ids(&alone), ["proof-retry"]);
    assert_eq!(alone[0]["hint"], "retry", "as the bar writes the others");
}

/// The agent's explanations can come after the results.
#[test]
fn a_node_that_changes_later_keeps_its_result() {
    let checks = open();
    let _ = ended(&checks, both()).unwrap();
    let mut explained = function("sym:a");
    explained["body"] = json!("The agent says: Why.\n\nChecked:\nChanged.");
    let other = json!({ "id": "file:b" });

    let shown = checks.changed(&json!(1), vec![explained, other.clone()]);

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
    let checks = open();
    let without = json!({ "nodes": [function("sym:a")], "actions": [] });
    checks.opened(&json!(2), &target(), ("b", "h"), &without);
    let kept: Vec<String> = lock(&checks.0).keys().cloned().collect();
    assert_eq!(kept, ["1"]);

    checks.closed(&json!({ "flow": 1 }));
    assert!(lock(&checks.0).is_empty());
    assert!(ended(&checks, both()).is_none());
}

/// Both checks speak on the same box, in any order.
#[test]
fn what_an_ai_found_stands_apart_from_what_was_checked() {
    let checks = open();
    let mut explained = function("sym:a");
    explained["body"] = json!("The agent says: Why.\n\nChecked, not from the agent:\nChanged.");
    let _ = checks.changed(&json!(1), vec![explained]);
    let _ = ended(&checks, both()).unwrap();
    let shown = checks
        .change(&json!(1), |open| open.problems = Problems::example("sym:a"))
        .unwrap();

    let a = node(&shown, "sym:a");
    assert_eq!(
        a["body"],
        "The agent says: Why.\n\nsmart found, not proven: Wrong.\n\n\
         Checked, not from an AI:\nChanged.\nNo test notices."
    );
    assert_eq!(a["tags"], json!(["changed", "risk", "ai"]));
    assert_eq!(a["card"]["lines"][0][2]["text"], " · AI: maybe a problem");
    assert_eq!(shown["filters"][0]["label"], "AI found 1");
}

/// Without the map no one can read what the run finds.
#[tokio::test]
async fn closing_the_map_stops_the_tests_of_both_checks() {
    for id in [MUTATE_ACTION_ID, FIND_ACTION_ID] {
        closing_stops(id).await;
    }
}

async fn closing_stops(id: &'static str) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join(DEFAULT_SOCKET_NAME);
    let listener = DaemonSocket::bind(&socket).unwrap();
    let checks = open();
    {
        let mut open = lock(&checks.0);
        let open = open.get_mut("1").unwrap();
        open.work.target.socket = socket.into();
        open.running = vec![Running {
            id,
            run: "r-1".to_owned(),
        }];
    }

    checks.closed(&json!({ "flow": 1 }));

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
