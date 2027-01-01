//! An open review and its pull request, and what the agent says of both.

use ruvi_plugin_sdk::protocol::{ReviewUpdateParams, UiFlowUpdateParams};
use serde::Deserialize as _;

use super::*;

impl Fixture {
    /// Ends `review` with all of it accepted into the pull request `branch`,
    /// where `a.rs` is `text`.
    fn end_in_pull_request(&self, review: u64, branch: &str, text: &str) {
        let path = self.dir.path().join("a.rs");
        self.reviews.resolved(
            &self.host,
            &json!({
                "review": review,
                "applied": [{ "path": path, "acceptedHunks": 1, "text": text }],
                "pullRequest": {
                    "repository": "o/n", "base": "main", "branch": branch, "commit": "c-1",
                    "ticket": "t-1",
                },
            }),
        );
    }
}

/// The agent's text comes at any time: it waits for no test, leaves the
/// tests' nodes alone, and stays when the review is joined again.
#[tokio::test]
async fn the_agents_explanation_stays_on_the_map() {
    let mut fx = Fixture::new();
    fx.open("a", 1).await;
    fx.asked(1).await.answer.send(green()).unwrap();
    fx.updated(1).await;
    fx.reviews.tests.explain(&fx.host, 1, false);
    let Some(Call::Words(asked)) = fx.calls.recv().await else {
        panic!("the agent was not asked");
    };
    let words = json!({ "file:a.rs": "Now louder.", "sym:t": "Tests it." });
    let steps = json!([{ "title": "It is louder", "nodes": ["file:a.rs"] }]);
    let paths = json!([{ "title": "You call it", "steps": steps }]);
    let answer = json!({ "words": words, "paths": paths, "turnUsage": null });
    asked.answer.send(answer).unwrap();
    let map = fx.updated(1).await;
    let told = fx.updated(1).await["paths"].clone();
    assert_eq!(told[0], paths[0]);
    assert_eq!(told[1]["title"], "What was checked");
    assert_eq!(told[1]["steps"][2]["nodes"], json!(["gates"]));
    UiFlowUpdateParams::deserialize(&json!({ "flow": 1, "paths": told })).unwrap();
    let nodes = map["upsertNodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1, "the test's node has its result");
    assert_eq!(
        nodes[0]["body"],
        "The agent says: Now louder.\n\nChecked, not from the agent:\nChanged."
    );
    assert_eq!(nodes[0]["target"]["review"], 1);

    std::fs::write(fx.dir.path().join("a.rs"), MOVED).unwrap();
    fx.reviews.tests.again(&fx.host, &[1]);
    let update = fx.joined(1).await;
    fx.host
        .complete(&json!({ "jsonrpc": "2.0", "id": update["id"], "result": null }));
    let map = fx.updated(1).await;
    let body = map["upsertNodes"][0]["body"].as_str().unwrap();
    assert!(body.contains("The agent says: Now louder."), "{body}");
    assert!(body.contains("Both sides changed"), "{body}");
}

/// The user's folder lacks what went to a pull request. The same agent's open
/// review goes on that pull request, from the code it has. The other agents
/// get nothing, and their reviews stay as they are.
#[tokio::test]
async fn code_in_a_pull_request_counts_only_for_its_chat() {
    let mut fx = Fixture::new();
    for (agent, review) in [("a", 1), ("b", 2), ("a", 3)] {
        fx.open(agent, review).await;
        fx.asked(review).await.answer.send(green()).unwrap();
        fx.updated(review).await;
    }
    fx.end_in_pull_request(1, "ruvi/louder", MOVED);
    let Some(Call::Saved(sent)) = fx.calls.recv().await else {
        panic!("sent to the other agents");
    };
    let file = json!({ "path": "a.rs", "before": OLD, "after": MOVED });
    assert_eq!(
        sent,
        json!({ "branch": "ruvi/louder", "commit": "c-1", "ticket": "t-1", "files": [file] })
    );

    let update = fx.joined(3).await;
    let continues = json!({ "branch": "ruvi/louder", "commit": "c-1", "ticket": "t-1" });
    assert_eq!(update["params"]["pullRequest"]["continues"], continues);
    let params = ReviewUpdateParams::deserialize(&update["params"]).unwrap();
    assert_eq!(
        params.pull_request.unwrap().continues.unwrap().ticket,
        "t-1"
    );
    let change = &update["params"]["changes"][0];
    assert_eq!(change["base"], json!({ "text": MOVED }));
    assert_eq!(change["edits"][0]["text"], JOINED);
    assert_eq!(change["path"], json!(fx.dir.path().join("a.rs")));
    fx.host
        .complete(&json!({ "jsonrpc": "2.0", "id": update["id"], "result": null }));
    // Its map, then its tests.
    fx.updated(3).await;
    fx.updated(3).await;
    fx.asked(3).await.answer.send(green()).unwrap();
    fx.updated(3).await;

    // The second part is on the same branch: the user's text stays the first.
    fx.end_in_pull_request(3, "ruvi/louder", JOINED);
    let Some(Call::Saved(sent)) = fx.calls.recv().await else {
        panic!("sent to the other agents");
    };
    let file = json!({ "path": "a.rs", "before": OLD, "after": JOINED });
    assert_eq!(sent["files"], json!([file]));
    fx.quiet().await;
}

/// A file that didn't fit the user's newest code is in the pull request again
/// once its review is accepted, and starts from what the user had then.
#[tokio::test]
async fn an_accepted_file_is_solved() {
    let mut fx = Fixture::new();
    fx.open("a", 1).await;
    let target = Target {
        id: "a".to_owned(),
        project_root: fx.dir.path().to_path_buf(),
        socket: fx.dir.path().join(DEFAULT_SOCKET_NAME).into(),
    };
    let solving = json!({
        "branch": "ruvi/louder", "commit": "c-0", "ticket": "t-0", "files": [],
        "solving": ["a.rs", "b.rs"],
    });
    let solving = serde_json::from_value(solving).unwrap();
    fx.reviews.sent.prepared(&target, 0, Some(solving));
    fx.end_in_pull_request(1, "ruvi/louder", MOVED);
    let sent = fx.reviews.sent.of(&target).unwrap();
    let file = json!({ "path": "a.rs", "before": OLD, "after": MOVED });
    let expected = json!({
        "branch": "ruvi/louder", "commit": "c-1", "ticket": "t-1", "files": [file],
        "solving": ["b.rs"],
    });
    assert_eq!(serde_json::to_value(sent).unwrap(), expected);
}

/// The title and the text come when the agent wrote them, and the tests when
/// they ran. The review's files are not sent again for that.
#[tokio::test]
async fn the_pull_requests_text_follows_the_review() {
    let mut fx = Fixture::new();
    fx.open("a", 1).await;
    let first = fx.pulls.recv().await.unwrap();
    let changes = json!([
        { "text": "## Changes" }, { "text": "- `a.rs`", "target": { "file": "a.rs" } },
    ]);
    assert_eq!(first["pullRequest"], json!({ "body": changes }));
    fx.asked(1).await.answer.send(green()).unwrap();
    fx.updated(1).await;
    fx.reviews.tests.explain(&fx.host, 1, false);
    let Some(Call::Words(asked)) = fx.calls.recv().await else {
        panic!("the agent was not asked");
    };
    let words = json!({
        "pull-request-title": "Make it\nlouder", "pull-request-text": "It was too quiet.",
        "file:a.rs": "Shouts now.",
    });
    let answer = json!({ "words": words, "turnUsage": null });
    asked.answer.send(answer).unwrap();
    fx.updated(1).await;
    let pull = loop {
        let told = fx.pulls.recv().await.unwrap();
        let pull = told["pullRequest"].clone();
        if pull["title"].is_string() && pull.to_string().contains("Checked with") {
            break pull;
        }
    };
    assert_eq!(pull["title"], "Make it louder");
    assert_eq!(pull["body"][0]["text"], "It was too quiet.");
    assert_eq!(pull["body"][2]["text"], "- Shouts now.\n  `a.rs`");
    assert_eq!(pull["body"][4]["text"], "- `t · Red→Green`");
}
