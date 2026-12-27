//! Accept one review and the others are tested again, against a fake daemon
//! that answers each `review/proofs` when the test says so.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::time::Duration;

use ruvi_harnessd::review::text_sha256;
use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::*;
use crate::chat::Target;
use crate::review::{Work, assemble_review};
use crate::review_accepted::Accepted;
use crate::review_heads::Reviews;

/// Long enough for a run that should not start to start.
const QUIET: Duration = Duration::from_millis(100);

/// A `review/proofs` the daemon got, and how to answer it.
struct Asked {
    head: String,
    answer: std::sync::mpsc::Sender<Value>,
}

/// One call the fake daemon got.
enum Call {
    Proofs(Asked),
    /// `chat/reviewed`.
    Saved,
}

fn daemon(dir: &Path) -> UnboundedReceiver<Call> {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    let (tx, rx) = unbounded_channel();
    std::thread::spawn(move || {
        while let Ok((stream, _)) = listener.accept_verified() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut writer = stream.try_clone().unwrap();
                let mut line = String::new();
                BufReader::new(stream).read_line(&mut line).unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let head = request["params"]["head"].as_str().unwrap().to_owned();
                if request["method"] == "review/join" {
                    let current = &request["params"]["files"][0]["current"];
                    if *current == UNJOINABLE {
                        // Dies before it answers.
                        return;
                    }
                    let joined = if *current == CONFLICT {
                        json!({
                            "path": "a.rs", "outcome": "held",
                            "detail": "conflict in a.rs",
                        })
                    } else {
                        // Both changed the file: `MOVED` with the agent's line.
                        assert_eq!(*current, MOVED);
                        json!({
                            "path": "a.rs", "outcome": "joined", "text": JOINED,
                            "bothSides": [{ "qualname": "b", "kind": "fn" }],
                        })
                    };
                    let result = json!({ "results": [joined] });
                    let reply = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
                    let _ = writeln!(writer, "{reply}");
                    return;
                }
                let result = if request["method"] == "review/proofs" {
                    let (answer, wait) = std::sync::mpsc::channel();
                    let _ = tx.send(Call::Proofs(Asked { head, answer }));
                    wait.recv().unwrap_or_default()
                } else {
                    let _ = tx.send(Call::Saved);
                    json!({})
                };
                let reply = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
                let _ = writeln!(writer, "{reply}");
            });
        }
    });
    rx
}

/// What the user's file holds, and what the agents make of it.
const OLD: &str = "a\nb\n";
const NEW: &str = "a\nB\n";
/// The user's file once another review was accepted, and that with `NEW`.
const MOVED: &str = "top\na\nb\n";
const JOINED: &str = "top\na\nB\n";
/// The user's file when the daemon can't answer a join.
const UNJOINABLE: &str = "the daemon dies\n";
/// The user's file when `review/join` holds the only file due to conflict.
const CONFLICT: &str = "conflict on both sides\n";

struct Fixture {
    dir: tempfile::TempDir,
    host: Host,
    ruvi: UnboundedReceiver<Value>,
    calls: UnboundedReceiver<Call>,
    reviews: Reviews,
    /// What the agents change besides `a.rs`.
    more: Vec<Value>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), OLD).unwrap();
        let calls = daemon(dir.path());
        let (tx, mut sent) = unbounded_channel::<Value>();
        let (forward, ruvi) = unbounded_channel();
        let host = Host::new(tx);
        // Ruvi has no open file; what else it is asked is up to the test.
        let answers = host.clone();
        tokio::spawn(async move {
            while let Some(message) = sent.recv().await {
                if message["method"] == methods::EDITOR_STATE {
                    answers.complete(&json!({
                        "jsonrpc": "2.0", "id": message["id"], "result": { "buffers": [] },
                    }));
                } else if forward.send(message).is_err() {
                    return;
                }
            }
        });
        Self {
            dir,
            host,
            ruvi,
            calls,
            reviews: Reviews::default(),
            more: Vec::new(),
        }
    }

    /// Opens review `review` of `agent`, whose map is the flow of the same
    /// number and has the box of one test and one of the changed file.
    async fn open(&mut self, agent: &str, review: u64) {
        let target = Target {
            id: agent.to_owned(),
            project_root: self.dir.path().to_path_buf(),
            socket: self.dir.path().join(DEFAULT_SOCKET_NAME),
        };
        let mut changes =
            vec![json!({ "path": "a.rs", "baseSha256": text_sha256(OLD), "text": NEW })];
        changes.extend(self.more.clone());
        let plan = serde_json::from_value(json!({ "changes": changes }));
        let work = Arc::new(Work {
            target: target.clone(),
            base: format!("base-{review}"),
            head: format!("head-{review}"),
            plan: plan.unwrap(),
        });
        let files = assemble_review(&self.host, &work).await.unwrap();
        self.reviews.tests.opened(OpenedReview {
            work: Arc::clone(&work),
            review,
            files,
            raw_nodes: Vec::new(),
            nodes: Vec::new(),
            accepted: Accepted::default(),
            outcomes: self.reviews.outcomes.clone(),
            mutations: self.reviews.mutations.clone(),
        });
        self.reviews
            .proposed(&target, review, &work.base, work.head.clone())
            .await;
        assert!(matches!(self.calls.recv().await, Some(Call::Saved)));
        let test = json!({ "id": "sym:t", "title": "t", "target": { "kind": "none" } });
        let file = json!({
            "id": "file:a.rs", "title": "a.rs", "body": "Changed.",
            "target": { "kind": "review", "file": "a.rs" },
        });
        let mut shown = file.clone();
        shown["target"]["review"] = json!(review);
        let nodes = (vec![test.clone(), file], vec![test, shown]);
        self.reviews
            .tests
            .mapped(&self.host, review, &json!(review), nodes);
    }

    /// Answers `review`'s proof run with `green()` and consumes its map update.
    async fn prove_green(&mut self, review: u64) -> Value {
        self.asked(review).await.answer.send(green()).unwrap();
        self.updated(review).await
    }

    /// Opens and proves `reviews` in order.
    async fn open_ready(&mut self, reviews: &[(&str, u64)]) {
        for &(agent, review) in reviews {
            self.open(agent, review).await;
            self.prove_green(review).await;
        }
    }

    fn reply_ok(&self, msg: &Value) {
        self.host
            .complete(&json!({ "jsonrpc": "2.0", "id": msg["id"], "result": null }));
    }

    /// The next `review/update`, which must be of `review`.
    async fn joined(&mut self, review: u64) -> Value {
        let update = self.ruvi.recv().await.unwrap();
        assert_eq!(update["method"], methods::REVIEW_UPDATE, "{update}");
        assert_eq!(update["params"]["review"], review);
        update
    }

    /// The next run, which must be of `review`.
    async fn asked(&mut self, review: u64) -> Asked {
        loop {
            match self.calls.recv().await.unwrap() {
                Call::Proofs(asked) => {
                    assert_eq!(asked.head, format!("head-{review}"));
                    return asked;
                }
                Call::Saved => {}
            }
        }
    }

    /// The next update of a map, which must be that of `review`.
    async fn updated(&mut self, review: u64) -> Value {
        let update = self.ruvi.recv().await.unwrap();
        assert_eq!(update["method"], methods::UI_FLOW_UPDATE);
        assert_eq!(update["params"]["flow"], review);
        self.host
            .complete(&json!({ "jsonrpc": "2.0", "id": update["id"], "result": null }));
        update["params"].clone()
    }

    fn end(&self, review: u64, accepted: u64) {
        let params =
            json!({ "review": review, "applied": [{ "path": "a.rs", "acceptedHunks": accepted }] });
        self.reviews.resolved(&self.host, &params);
    }

    fn undo(&self, review: u64, undone: bool) {
        let params = json!({ "review": review, "files": [{ "path": "a.rs", "undone": undone }] });
        self.reviews.undone(&self.host, &params);
    }

    /// Nothing more reaches the daemon or Ruvi, saves aside.
    async fn quiet(&mut self) {
        tokio::time::sleep(QUIET).await;
        while let Ok(call) = self.calls.try_recv() {
            assert!(matches!(call, Call::Saved), "tested for nothing");
        }
        assert!(self.ruvi.try_recv().is_err());
    }
}

fn assert_stale_node(params: &Value) -> &str {
    let node = &params["upsertNodes"][0];
    assert_eq!(node["id"], REJOIN_STALE_NODE_ID);
    assert_eq!(node["kind"], "risk");
    assert_eq!(node["actions"][0]["id"], REJOIN_ACTION_ID);
    node["body"].as_str().unwrap()
}

/// An answer with the checks and one proven test.
fn green() -> Value {
    json!({
        "nodes": [
            { "id": "sym:t", "title": "t · Red→Green", "target": { "kind": "none" } },
            { "id": "sym:outside", "title": "o", "target": { "kind": "none" } },
            { "id": GATES_NODE_ID, "title": "Checks", "target": { "kind": "none" } },
        ],
        "groups": [{ "label": "Tests" }],
        "errors": [],
    })
}

/// An answer that says nothing could be tested.
fn untested() -> Value {
    json!({
        "nodes": [{ "id": GATES_NODE_ID, "title": "Not tested", "target": { "kind": "none" } }],
        "groups": [],
        "errors": [],
    })
}

/// The proof of the Collective's part 5: accept A, and B is tested again. Its
/// old results are marked at once, and none of them outlives the new ones.
#[tokio::test]
async fn accepting_one_review_tests_the_other_again() {
    let mut fx = Fixture::new();
    fx.open_ready(&[("a", 1)]).await;
    fx.open("b", 2).await;
    let first = fx.prove_green(2).await;
    assert_eq!(first["upsertNodes"].as_array().unwrap().len(), 3);
    assert!(first.get("removeNodes").is_none());

    fx.end(1, 1);
    // The daemon knows how far the user is before it joins again.
    assert!(matches!(fx.calls.recv().await, Some(Call::Saved)));
    let again = fx.updated(2).await;
    assert_eq!(again["upsertNodes"][0]["id"], GATES_NODE_ID);
    assert_eq!(again["upsertNodes"][0]["title"], AGAIN_TITLE);
    fx.asked(2).await.answer.send(untested()).unwrap();
    let second = fx.updated(2).await;
    assert_eq!(second["upsertNodes"][0]["title"], "Not tested");
    assert_eq!(second["upsertNodes"][1]["title"], "t");
    assert_eq!(second["removeNodes"], json!(["sym:outside"]));
    assert_eq!(second["groups"], json!([]));
    fx.quiet().await;
}

/// A rejected review changes nothing for other agents, but the same agent's
/// later review was tested with it in.
#[tokio::test]
async fn a_rejection_tests_only_the_agents_later_reviews_again() {
    let mut fx = Fixture::new();
    fx.open_ready(&[("a", 1), ("b", 2), ("a", 3)]).await;
    fx.end(1, 0);
    fx.updated(3).await;
    fx.prove_green(3).await;
    fx.quiet().await;
    fx.end(3, 0);
    fx.quiet().await;
}

/// Results of a run that was going when the files changed are never shown,
/// and any number of changes meanwhile costs one more run.
#[tokio::test]
async fn an_out_of_date_run_is_not_shown() {
    let mut fx = Fixture::new();
    fx.open("b", 1).await;
    let old = fx.asked(1).await;
    fx.open_ready(&[("a", 2), ("a", 3)]).await;
    fx.end(3, 1);
    fx.updated(2).await;
    let two = fx.asked(2).await;
    fx.end(2, 1);
    two.answer.send(green()).unwrap();
    tokio::time::sleep(QUIET).await;
    old.answer.send(untested()).unwrap();
    let shown = fx.prove_green(1).await;
    assert_eq!(shown["upsertNodes"].as_array().unwrap().len(), 3);
    fx.quiet().await;
}

/// What the user accepted changed the file of the open review: Ruvi gets it
/// joined with the new text before it is tested again, and its map says that
/// both sides changed it.
#[tokio::test]
async fn an_accepted_change_to_the_same_file_joins_the_open_review_again() {
    let mut fx = Fixture::new();
    fx.open_ready(&[("a", 1), ("b", 2)]).await;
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
    fx.reply_ok(&update);

    let map = fx.updated(2).await;
    let nodes = map["upsertNodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["kind"], "risk");
    assert_eq!(nodes[0]["target"]["review"], 2);
    assert_eq!(fx.updated(2).await["upsertNodes"][0]["title"], AGAIN_TITLE);
    fx.prove_green(2).await;
    // Accepted again with nothing changed: tested, not joined.
    fx.open_ready(&[("c", 3)]).await;
    fx.end(3, 1);
    assert_eq!(fx.updated(2).await["upsertNodes"][0]["title"], AGAIN_TITLE);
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

/// Undoing or redoing accepted code tests the open reviews of that project
/// again. A review where nothing was accepted has nothing to undo.
#[tokio::test]
async fn undoing_accepted_code_tests_the_open_reviews_again() {
    let mut fx = Fixture::new();
    fx.open_ready(&[("a", 1), ("b", 2), ("c", 3)]).await;
    fx.end(3, 0);
    fx.end(1, 1);
    fx.updated(2).await;
    fx.prove_green(2).await;
    for undone in [true, false] {
        fx.undo(1, undone);
        assert_eq!(fx.updated(2).await["upsertNodes"][0]["title"], AGAIN_TITLE);
        fx.prove_green(2).await;
    }
    fx.undo(3, true);
    fx.quiet().await;
}

/// The daemon runs one proof of an agent at a time and refuses a second.
#[tokio::test]
async fn an_agents_reviews_take_turns() {
    let mut fx = Fixture::new();
    fx.open("a", 1).await;
    let first = fx.asked(1).await;
    fx.open("a", 2).await;
    fx.quiet().await;
    first.answer.send(green()).unwrap();
    fx.updated(1).await;
    fx.prove_green(2).await;
}

/// Closing the map stops the tests of that review, not what its end does to
/// the others.
#[tokio::test]
async fn a_closed_map_is_not_tested_and_still_counts_when_accepted() {
    let mut fx = Fixture::new();
    fx.open_ready(&[("a", 1), ("b", 2), ("c", 3)]).await;
    fx.reviews.tests.closed(&json!({ "flow": 1 }));
    fx.reviews.tests.closed(&json!({ "flow": 3 }));
    fx.end(1, 1);
    fx.updated(2).await;
    fx.prove_green(2).await;
    fx.quiet().await;
}
