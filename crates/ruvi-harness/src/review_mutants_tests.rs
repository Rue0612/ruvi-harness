use serde_json::json;

use super::*;

fn mutable() -> Mutable {
    let nodes = [
        json!({ "id": "sym:a", "body": "Changed.", "kind": "explain", "tags": ["changed"] }),
        json!({ "id": MUTATE_NODE_ID, "body": "Press t.", "kind": "question",
                "actions": [{ "id": MUTATE_ACTION_ID }] }),
    ];
    Mutable {
        target: Target {
            id: "a-1".to_owned(),
            project_root: ".".into(),
            socket: std::path::Path::new("daemon.sock").into(),
        },
        base: String::new(),
        head: String::new(),
        nodes: nodes
            .into_iter()
            .map(|n| (n["id"].as_str().unwrap().to_owned(), n))
            .collect(),
        running: false,
    }
}

#[test]
fn a_result_is_added_to_its_function_and_the_item_keeps_its_action() {
    let answer = json!({
        "results": [{ "node": "sym:a", "sentence": "No test notices.", "risk": true }],
        "summary": "Broke 1.",
        "errors": ["cargo could not start."],
    });

    let nodes = result_nodes(&mutable(), &answer);

    assert_eq!(nodes[0]["body"], "Changed.\nNo test notices.");
    assert_eq!(nodes[0]["kind"], "risk");
    assert_eq!(nodes[0]["tags"], json!(["changed", "risk"]));
    assert_eq!(nodes[1]["body"], "Broke 1. cargo could not start.");
    assert_eq!(nodes[1]["actions"][0]["id"], MUTATE_ACTION_ID);
}

#[test]
fn only_a_walkthrough_with_the_item_is_kept_and_closing_drops_it() {
    let mutations = Mutations::default();
    let target = mutable().target;

    mutations.opened(&json!(1), &target, "b", "h", &json!([{ "id": "sym:a" }]));
    mutations.opened(
        &json!(2),
        &target,
        "b",
        "h",
        &json!([{ "id": MUTATE_NODE_ID }]),
    );
    let kept: Vec<String> = mutations.lock().keys().cloned().collect();
    mutations.closed(&json!({ "flow": 2 }));

    assert_eq!(kept, ["2"]);
    assert!(mutations.lock().is_empty());
}
