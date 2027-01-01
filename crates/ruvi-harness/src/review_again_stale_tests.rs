use super::*;
use crate::review_rejoin::REJOIN_ACTION_ID;
use crate::review_rejoin::REJOIN_STALE_NODE_ID;

fn assert_stale_node(params: &Value) -> &str {
    let node = params["upsertNodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == REJOIN_STALE_NODE_ID)
        .expect("rejoin-stale node present");
    assert_eq!(node["kind"], "risk");
    assert_eq!(node["actions"][0]["id"], REJOIN_ACTION_ID);
    assert_eq!(params["actions"][0]["id"], REJOIN_ACTION_ID, "on the map");
    node["body"].as_str().unwrap()
}

/// A failed join leaves the open review alone, skips stale proofs, upserts a
/// stale risk node with a Rejoin action, and updates the chat review block.
#[tokio::test]
async fn a_failed_join_leaves_the_open_review_alone() {
    let mut fx = Fixture::new();
    // With another file in it, the review could still be updated.
    fx.more = vec![json!({ "path": "new.rs", "text": "new\n" })];
    fx.open_ready(&[("a", 1), ("b", 2)]).await;
    let target_b = fx.reviews.tests.waiting(2).unwrap().work.target.clone();
    let feed = crate::chat_feed::Feed::new(fx.host.clone(), 9, crate::news::News::default());
    fx.reviews
        .outcomes
        .opened(2, &target_b, &feed, "Review 2 · 2 files".to_owned());
    for method in [methods::CHAT_APPEND, methods::CHAT_PENDING] {
        let msg = fx.ruvi.recv().await.unwrap();
        assert_eq!(msg["method"], method);
        fx.reply_ok(&msg);
    }
    std::fs::write(fx.dir.path().join("a.rs"), UNJOINABLE).unwrap();
    fx.end(1, 1);
    let (mut saw_node, mut saw_chat) = (false, false);
    while !saw_node || !saw_chat {
        let msg = fx.ruvi.recv().await.unwrap();
        fx.reply_ok(&msg);
        match msg["method"].as_str().unwrap() {
            methods::UI_FLOW_UPDATE => {
                assert_stale_node(&msg["params"]);
                saw_node = true;
            }
            methods::CHAT_UPDATE => {
                assert!(msg["params"]["text"].as_str().unwrap().contains("stale"));
                saw_chat = true;
            }
            other => panic!("unexpected call {other}: {msg}"),
        }
    }
    fx.quiet().await;
}

/// An all-held rejoin skips proofs, surfaces a stale risk node with a Rejoin
/// action, recovers when Rejoin is triggered after fixing the file, and emits a
/// `ui/notify` warning when the walkthrough map is closed.
#[tokio::test]
async fn an_all_held_rejoin_skips_proofs_surfaces_risk_and_recovers_on_rejoin() {
    let mut fx = Fixture::new();
    fx.open_ready(&[("a", 1), ("b", 2)]).await;
    std::fs::write(fx.dir.path().join("a.rs"), CONFLICT).unwrap();
    fx.end(1, 1);
    let empty_update = fx.joined(2).await;
    assert_eq!(empty_update["params"]["changes"][0]["edits"], json!([]));
    fx.reply_ok(&empty_update);
    let stale = fx.updated(2).await;
    assert!(assert_stale_node(&stale).contains("conflict in a.rs"));
    fx.quiet().await;

    std::fs::write(fx.dir.path().join("a.rs"), OLD).unwrap();
    let act = json!({ "flow": 2, "action": REJOIN_ACTION_ID });
    fx.reviews.tests.action(&fx.host, &act);
    let restored = fx.joined(2).await;
    assert_eq!(restored["params"]["changes"][0]["edits"][0]["text"], NEW);
    fx.reply_ok(&restored);
    let cleared = fx.updated(2).await;
    assert_eq!(cleared["removeNodes"], json!([REJOIN_STALE_NODE_ID]));
    assert_eq!(cleared["actions"], json!([]));
    assert_eq!(fx.updated(2).await["upsertNodes"][0]["title"], AGAIN_TITLE);
    fx.prove_green(2).await;

    fx.reviews.tests.closed(&json!({ "flow": 2 }));
    std::fs::write(fx.dir.path().join("a.rs"), CONFLICT).unwrap();
    fx.reviews.tests.again(&fx.host, &[2]);
    let closed_update = fx.joined(2).await;
    fx.reply_ok(&closed_update);
    let notify = fx.ruvi.recv().await.unwrap();
    assert_eq!(notify["method"], methods::UI_NOTIFY);
    assert_eq!(notify["params"]["level"], "warn");
    let msg = notify["params"]["message"].as_str().unwrap();
    assert!(msg.contains("stale"), "{msg}");
    fx.reply_ok(&notify);
    fx.quiet().await;
}

/// The next update of `review` in Ruvi, which has nothing to accept because the
/// user has the work.
async fn emptied(fx: &mut Fixture, review: u64) {
    let update = fx.joined(review).await;
    let path = fx.dir.path().join("a.rs");
    let nothing = json!([{ "path": path, "edits": [] }]);
    assert_eq!(update["params"]["changes"], nothing);
    let description = update["params"]["description"].as_str().unwrap();
    assert!(
        description.starts_with("Nothing changed: your files already"),
        "{description}"
    );
    fx.reply_ok(&update);
}

/// The user has all the work of an open review by now: nothing is held, so it
/// is not stale, and it is tested as ever.
#[tokio::test]
async fn a_review_the_user_has_all_of_by_now_is_not_stale() {
    let mut fx = Fixture::new();
    fx.open_ready(&[("a", 1), ("b", 2)]).await;
    std::fs::write(fx.dir.path().join("a.rs"), NEW).unwrap();
    fx.end(1, 1);
    emptied(&mut fx, 2).await;
    let map = fx.updated(2).await;
    let nodes = map["upsertNodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1, "{map}");
    let body = nodes[0]["body"].as_str().unwrap();
    assert!(body.contains("your file has this text already"), "{body}");
    assert_eq!(fx.updated(2).await["upsertNodes"][0]["title"], AGAIN_TITLE);
    fx.prove_green(2).await;
    // The same again: tested, and Ruvi's review is left alone.
    fx.reviews.tests.again(&fx.host, &[2]);
    assert_eq!(fx.updated(2).await["upsertNodes"][0]["title"], AGAIN_TITLE);
    fx.prove_green(2).await;
    fx.quiet().await;
}

/// A stale review whose files were held says so no more once the user has
/// their text.
#[tokio::test]
async fn a_stale_review_the_user_has_all_of_by_now_is_current_again() {
    let mut fx = Fixture::new();
    fx.open_ready(&[("a", 1), ("b", 2)]).await;
    std::fs::write(fx.dir.path().join("a.rs"), CONFLICT).unwrap();
    fx.end(1, 1);
    let held = fx.joined(2).await;
    fx.reply_ok(&held);
    assert_stale_node(&fx.updated(2).await);

    std::fs::write(fx.dir.path().join("a.rs"), NEW).unwrap();
    let act = json!({ "flow": 2, "action": REJOIN_ACTION_ID });
    fx.reviews.tests.action(&fx.host, &act);
    emptied(&mut fx, 2).await;
    let cleared = fx.updated(2).await;
    assert_eq!(cleared["removeNodes"], json!([REJOIN_STALE_NODE_ID]));
    assert_eq!(fx.updated(2).await["upsertNodes"][0]["title"], AGAIN_TITLE);
    fx.prove_green(2).await;
    fx.quiet().await;
}

/// A review that opened with nothing to accept yet (decision 0145), beside a
/// file that was held from the start, does not turn stale by itself.
#[tokio::test]
async fn a_review_that_waits_is_not_stale_when_nothing_changed() {
    let mut fx = Fixture::new();
    fx.more = vec![json!({ "path": "big.rs" })];
    std::fs::write(fx.dir.path().join("a.rs"), NEW).unwrap();
    fx.open_ready(&[("a", 1)]).await;
    fx.reviews.tests.again(&fx.host, &[1]);
    assert_eq!(fx.updated(1).await["upsertNodes"][0]["title"], AGAIN_TITLE);
    fx.prove_green(1).await;
    fx.quiet().await;
}
