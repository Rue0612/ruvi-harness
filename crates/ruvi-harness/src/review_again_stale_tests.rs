use super::*;

fn assert_stale_node(params: &Value) -> &str {
    let node = &params["upsertNodes"][0];
    assert_eq!(node["id"], REJOIN_STALE_NODE_ID);
    assert_eq!(node["kind"], "risk");
    assert_eq!(node["actions"][0]["id"], REJOIN_ACTION_ID);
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
    let stale = fx.updated(2).await;
    assert!(assert_stale_node(&stale).contains("conflict in a.rs"));
    fx.quiet().await;

    std::fs::write(fx.dir.path().join("a.rs"), OLD).unwrap();
    let act = json!({ "flow": 2, "action": REJOIN_ACTION_ID });
    fx.reviews.tests.action(&fx.host, &act);
    let cleared = fx.updated(2).await;
    assert_eq!(cleared["removeNodes"], json!([REJOIN_STALE_NODE_ID]));
    assert_eq!(fx.updated(2).await["upsertNodes"][0]["title"], AGAIN_TITLE);
    fx.prove_green(2).await;

    fx.reviews.tests.closed(&json!({ "flow": 2 }));
    std::fs::write(fx.dir.path().join("a.rs"), CONFLICT).unwrap();
    fx.reviews.tests.again(&fx.host, &[2]);
    let notify = fx.ruvi.recv().await.unwrap();
    assert_eq!(notify["method"], methods::UI_NOTIFY);
    assert_eq!(notify["params"]["level"], "warn");
    let msg = notify["params"]["message"].as_str().unwrap();
    assert!(msg.contains("stale"), "{msg}");
    fx.reply_ok(&notify);
    fx.quiet().await;
}
