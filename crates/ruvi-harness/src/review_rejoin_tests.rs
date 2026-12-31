//! Open reviews joined with a file that changed under them.

use super::*;

/// What the user accepted changed the file of the open review: Ruvi gets it
/// joined with the new text before it is tested again, and its map says that
/// both sides changed it.
#[tokio::test]
async fn an_accepted_change_to_the_same_file_joins_the_open_review_again() {
    let mut fx = Fixture::new();
    for (agent, review) in [("a", 1), ("b", 2)] {
        fx.open(agent, review).await;
        fx.asked(review).await.answer.send(green()).unwrap();
        fx.updated(review).await;
    }
    std::fs::write(fx.dir.path().join("a.rs"), MOVED).unwrap();
    fx.end(1, 1);
    // The user typed meanwhile: it is joined again.
    let typed = fx.joined(2).await;
    let error = json!({ "code": -32011, "message": "stale" });
    fx.host
        .complete(&json!({ "jsonrpc": "2.0", "id": typed["id"], "error": error }));
    let update = fx.joined(2).await;
    let edit = &update["params"]["changes"][0]["edits"][0];
    assert_eq!(edit["text"], JOINED);
    assert_eq!(edit["end"]["line"], 3);
    let description = update["params"]["description"].as_str().unwrap();
    assert!(
        description.contains("Edited on both sides"),
        "{description}"
    );
    fx.host
        .complete(&json!({ "jsonrpc": "2.0", "id": update["id"], "result": null }));

    let map = fx.updated(2).await;
    let nodes = map["upsertNodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["kind"], "risk");
    assert_eq!(nodes[0]["target"]["review"], 2);
    assert_eq!(fx.updated(2).await["upsertNodes"][0]["title"], AGAIN_TITLE);
    fx.asked(2).await.answer.send(green()).unwrap();
    fx.updated(2).await;
    // Accepted again with nothing changed: tested, not joined.
    fx.open("c", 3).await;
    fx.asked(3).await.answer.send(green()).unwrap();
    fx.updated(3).await;
    fx.end(3, 1);
    assert_eq!(fx.updated(2).await["upsertNodes"][0]["title"], AGAIN_TITLE);
}

/// Regression: a join that failed took the agent's changes out of the open
/// review. It stays as it was, and Ruvi refuses to apply what is out of date.
#[tokio::test]
async fn a_failed_join_leaves_the_open_review_alone() {
    let mut fx = Fixture::new();
    // With another file in it, the review could still be updated.
    fx.more = vec![json!({ "path": "new.rs", "text": "new\n" })];
    for (agent, review) in [("a", 1), ("b", 2)] {
        fx.open(agent, review).await;
        fx.asked(review).await.answer.send(green()).unwrap();
        fx.updated(review).await;
    }
    std::fs::write(fx.dir.path().join("a.rs"), UNJOINABLE).unwrap();
    fx.end(1, 1);
    // No `review/update` comes before the map's.
    assert_eq!(fx.updated(2).await["upsertNodes"][0]["title"], AGAIN_TITLE);
    fx.asked(2).await.answer.send(green()).unwrap();
    fx.updated(2).await;
    fx.quiet().await;
}

/// Regression: an open review whose only file changed on the same lines stayed
/// as it was, and answering it only said "changed on disk". It now proposes
/// nothing for the file and says where the agent's work is.
#[tokio::test]
async fn a_review_with_nothing_left_to_apply_says_why() {
    let mut fx = Fixture::new();
    for (agent, review) in [("a", 1), ("b", 2)] {
        fx.open(agent, review).await;
        fx.asked(review).await.answer.send(green()).unwrap();
        fx.updated(review).await;
    }
    std::fs::write(fx.dir.path().join("a.rs"), CLASHES).unwrap();
    fx.end(1, 1);
    let update = fx.joined(2).await;
    let changes = &update["params"]["changes"];
    let path = fx.dir.path().join("a.rs");
    assert_eq!(*changes, json!([{ "path": path, "edits": [] }]));
    let description = update["params"]["description"].as_str().unwrap();
    assert!(description.contains("a.rs: same lines"), "{description}");
    fx.host
        .complete(&json!({ "jsonrpc": "2.0", "id": update["id"], "result": null }));
    let map = fx.updated(2).await;
    let body = map["upsertNodes"][0]["body"].as_str().unwrap();
    assert!(body.contains("Not in the review: same lines."), "{body}");
}
