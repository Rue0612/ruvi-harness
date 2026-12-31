//! The review after a turn: which files are proposed, which are held, and the
//! calls to a fake daemon and a fake Ruvi.

use std::io::{BufRead, BufReader, Write};
use std::thread::JoinHandle;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use tokio::sync::mpsc;

use super::*;

const ROOT: &str = "/p";
const OLD: &str = "fn a() {}\n";
const NEW: &str = "fn a() { b() }\n";
const BUFFER: u64 = 4;
const VERSION: u64 = 11;

fn write(path: &str, base: Option<&str>, text: &str) -> Change {
    Change {
        path: path.to_owned(),
        base_sha256: base.map(text_sha256),
        text: Some(text.to_owned()),
        delete: false,
    }
}

fn on_disk(text: &str) -> Current {
    Current::Text {
        text: text.to_owned(),
        buffer: None,
    }
}

/// Adds a file as [`assemble_review`] does. Answers whether it waits for the
/// daemon to join it.
fn add(review: &mut Review, change: Change, current: Current) -> bool {
    let diverged = review.classify_change(Path::new(ROOT), change, current);
    diverged.is_some()
}

#[test]
fn end_of_counts_lines_and_chars() {
    assert_eq!(end_of(""), Position { line: 0, col: 0 });
    assert_eq!(end_of("ab\n"), Position { line: 1, col: 0 });
    assert_eq!(end_of("ab\nçé"), Position { line: 1, col: 2 });
}

#[test]
fn an_unchanged_file_on_disk_is_replaced_whole() {
    let mut review = Review::default();
    add(&mut review, write("a.rs", Some(OLD), NEW), on_disk(OLD));
    assert_eq!(
        review.proposed,
        vec![json!({
            "path": "/p/a.rs",
            "edits": [{ "start": { "line": 0, "col": 0 }, "end": { "line": 1, "col": 0 }, "text": NEW }],
        })]
    );
    assert_eq!(review.held, Vec::<(String, String)>::new());
}

#[test]
fn an_open_buffer_is_targeted_with_its_version() {
    let mut review = Review::default();
    let current = Current::Text {
        text: OLD.to_owned(),
        buffer: Some((BUFFER, VERSION)),
    };
    add(&mut review, write("a.rs", Some(OLD), NEW), current);
    assert_eq!(review.proposed[0]["buffer"], BUFFER);
    assert_eq!(review.proposed[0]["version"], VERSION);
    assert!(review.proposed[0].get("path").is_none());
}

#[test]
fn a_new_file_is_proposed_only_while_the_user_has_none() {
    let mut review = Review::default();
    add(&mut review, write("n.rs", None, NEW), Current::Missing);
    let mine = on_disk("mine\n");
    assert!(add(&mut review, write("m.rs", None, NEW), mine));
    assert_eq!(review.proposed.len(), 1);
    assert_eq!(
        review.proposed[0]["edits"][0]["end"],
        json!({ "line": 0, "col": 0 })
    );
    assert_eq!(review.held, Vec::<(String, String)>::new());
}

#[test]
fn the_users_own_changes_are_joined_and_what_cant_be_read_is_held() {
    let mut review = Review::default();
    let change = |path| write(path, Some(OLD), NEW);
    assert!(add(&mut review, change("a.rs"), on_disk("edited\n")));
    assert!(add(&mut review, change("b.rs"), Current::Missing));
    assert!(!add(&mut review, change("c.rs"), Current::Unreadable));
    review.left_out(vec![LeftOut {
        path: "logo.png".to_owned(),
        reason: "binary".to_owned(),
    }]);
    assert_eq!(review.proposed, Vec::<Value>::new());
    let skipped = Skipped {
        symlinks: 1,
        ..Skipped::default()
    };
    assert_eq!(
        review.summary("ruvi/agent/a-1", &skipped).unwrap(),
        "Not in the review. Copy them by hand from the worktree (`:harness open a-1`):\n\
         - c.rs: changed on both sides\n\
         - logo.png: binary\n\
         - 1 entries git does not review here (symlinks, submodules, unsafe paths)"
    );
}

#[test]
fn a_review_without_held_files_has_no_summary() {
    let mut review = Review::default();
    add(&mut review, write("a.rs", Some(OLD), NEW), on_disk(OLD));
    assert_eq!(review.summary("b", &Skipped::default()), None);
}

#[test]
fn the_review_says_which_file_is_the_test_that_judged_the_work() {
    let mut review = Review::default();
    let work = Work {
        target: target(Path::new("/s"), Path::new(ROOT)),
        base: "b".repeat(40),
        head: "h".repeat(40),
        plan: serde_json::from_value(json!({ "judgingTest": "tests/a.rs" })).unwrap(),
    };
    assert_eq!(work.summary(&review), None, "you have it already");
    let test = write("tests/a.rs", None, NEW);
    add(&mut review, test, Current::Missing);
    assert_eq!(
        work.summary(&review).unwrap(),
        "tests/a.rs is the test of the plan that judged this work. The agent did not write it."
    );
}

#[test]
fn files_past_the_budget_are_held() {
    let mut review = Review::default();
    let big = "x".repeat(PROPOSE_BUDGET_BYTES / 2);
    for path in ["a", "b", "c"] {
        add(&mut review, write(path, None, &big), Current::Missing);
    }
    assert_eq!(review.proposed.len(), 1);
    assert_eq!(review.held.len(), 2);
    assert_eq!(review.held[0].1, "the review is full");
}

/// Keeps the head of each `chat/reviewed` a test daemon is told.
type Saved = std::sync::mpsc::Sender<String>;

/// A daemon that answers `daemon/status` with `policy` and, when it is
/// `review`, one `review/prepare` with `prepared`, and returns the prepare
/// request it saw. It then takes `saves` calls of `chat/reviewed`.
fn daemon(
    dir: &Path,
    policy: &'static str,
    prepared: Value,
    (saves, tell): (usize, Saved),
) -> JoinHandle<Option<Value>> {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    std::thread::spawn(move || {
        let calls = saves + if policy == REVIEW_POLICY { 2 } else { 1 };
        let mut seen = None;
        let mut answered = 0;
        while answered < calls {
            let stream = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 0 {
                let request: Value = serde_json::from_str(&line).unwrap();
                // Asked for on the side, at any time: left unanswered.
                let method = request["method"].as_str().unwrap();
                if method.starts_with("review/proofs") {
                    break;
                }
                answered += 1;
                let result = match method {
                    "daemon/status" => json!({ "writePolicy": policy }),
                    "review/prepare" => {
                        seen = Some(request["params"].clone());
                        prepared.clone()
                    }
                    "chat/reviewed" => {
                        let head = request["params"]["head"].as_str().unwrap();
                        tell.send(head.to_owned()).unwrap();
                        json!({})
                    }
                    other => panic!("unexpected call {other}"),
                };
                let reply = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
                writeln!(writer, "{reply}").unwrap();
                line.clear();
            }
        }
        seen
    })
}

fn target(dir: &Path, root: &Path) -> Target {
    Target {
        id: "a-1".to_owned(),
        project_root: root.to_path_buf(),
        socket: dir.join(DEFAULT_SOCKET_NAME).into(),
    }
}

/// The next message to Ruvi, which must be a `method` request.
async fn expect(rx: &mut mpsc::UnboundedReceiver<Value>, method: &str) -> Value {
    let message = rx.recv().await.unwrap();
    assert_eq!(message["method"], method, "{message}");
    message
}

fn answer(host: &Host, request: &Value, result: &Value) {
    host.complete(&json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }));
}

#[tokio::test]
async fn a_turn_ends_in_one_review_and_the_next_starts_after_it() {
    let (sock, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(root.path().join("a.rs"), OLD).unwrap();
    std::fs::write(root.path().join("gone.rs"), OLD).unwrap();
    std::fs::write(root.path().join("kept.rs"), "mine\n").unwrap();
    let prepared = json!({
        "base": "b".repeat(40),
        "head": "h".repeat(40),
        "plan": {
            "changes": [
                { "path": "a.rs", "base": "x", "baseSha256": text_sha256(OLD), "text": NEW },
                { "path": "gone.rs", "base": "y", "baseSha256": text_sha256(OLD), "delete": true },
                { "path": "kept.rs", "base": "y", "baseSha256": text_sha256(OLD), "delete": true },
            ],
            "leftOut": [],
            "skipped": { "symlinks": 0, "submodules": 0, "unsafePaths": 0, "other": 0 },
        },
        "walkthrough": {
            "title": "Walkthrough",
            "nodes": [
                { "id": "summary", "title": "Walkthrough", "target": { "kind": "none" } },
                { "id": "a", "title": "a", "body": "Changed.", "target": { "kind": "review", "file": "a.rs" } },
                { "id": "g", "title": "g", "body": "Removed.", "target": { "kind": "review", "file": "gone.rs" } },
                { "id": "k", "title": "k", "body": "Removed.", "target": { "kind": "review", "file": "kept.rs" } },
            ],
        },
    });
    let (saved, heads) = std::sync::mpsc::channel();
    let served = daemon(sock.path(), REVIEW_POLICY, prepared, (2, saved));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (host, reviews, target) = (
        Host::new(tx),
        Reviews::default(),
        target(sock.path(), root.path()),
    );
    let run = tokio::spawn({
        let (host, reviews, target) = (host.clone(), reviews.clone(), target.clone());
        async move {
            let (tx, rx) = std::sync::mpsc::channel();
            let opened = move |review, note| tx.send((review, note)).unwrap();
            let rest = after_turn(&host, &target, &reviews, opened, false).await;
            (rest, rx.recv())
        }
    });
    let state = expect(&mut rx, methods::EDITOR_STATE).await;
    answer(&host, &state, &json!({ "buffers": [] }));
    let propose = expect(&mut rx, methods::REVIEW_PROPOSE).await;
    assert_eq!(propose["params"]["title"], "Review a-1");
    assert_eq!(propose["params"]["changes"].as_array().unwrap().len(), 2);
    assert_eq!(
        propose["params"]["changes"][0]["path"],
        root.path().join("a.rs").display().to_string()
    );
    let gone = root.path().canonicalize().unwrap().join("gone.rs");
    assert_eq!(
        propose["params"]["changes"][1],
        json!({ "path": gone, "delete": true })
    );
    answer(&host, &propose, &json!({ "review": 5 }));
    let flow = expect(&mut rx, methods::UI_FLOW_OPEN).await;
    let nodes = &flow["params"]["nodes"];
    assert_eq!(
        nodes[1]["target"],
        json!({ "kind": "review", "file": "a.rs", "review": 5 })
    );
    assert_eq!(
        nodes[2]["target"],
        json!({ "kind": "review", "file": "gone.rs", "review": 5 })
    );
    assert_eq!(nodes[2]["body"], format!("Removed.\n{GOES}"));
    assert_eq!(nodes[3]["target"], json!({ "kind": "none" }));
    assert_eq!(
        nodes[3]["body"],
        "Removed.\nNot in the review: deleted; you changed it since."
    );
    answer(&host, &flow, &json!({ "flow": 1 }));
    let (rest, opened) = run.await.unwrap();
    assert_eq!(rest, Ok(None));
    let (id, note) = opened.unwrap();
    assert_eq!(id, 5);
    assert!(
        note.starts_with("Review 5 · 2 files\nNot in the review."),
        "{note}"
    );
    assert!(note.contains("kept.rs: deleted"), "{note}");
    assert_eq!(reviews.since(&target), Some("h".repeat(40)));
    // Closing Ruvi now would lose the review, so its work is not done yet.
    assert_eq!(heads.recv().unwrap(), "b".repeat(40));
    reviews.resolved(&host, &json!({ "review": 5, "decision": "accepted" }));
    let done = tokio::task::spawn_blocking(move || heads.recv().unwrap());
    assert_eq!(done.await.unwrap(), "h".repeat(40));
    let seen = served.join().unwrap().unwrap();
    assert!(seen.get("since").is_none());
}

#[tokio::test]
async fn other_write_policies_emit_a_visible_notice_and_open_no_review() {
    let (sock, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (saved, _) = std::sync::mpsc::channel();
    let served = daemon(sock.path(), "auto_apply", Value::Null, (0, saved));
    let (tx, _rx) = mpsc::unbounded_channel();
    let (host, reviews) = (Host::new(tx), Reviews::default());
    let target = target(sock.path(), root.path());
    let notice = after_turn(&host, &target, &reviews, |_, _| (), false)
        .await
        .unwrap()
        .expect("non-review writePolicy must surface a visible notice");
    assert!(notice.contains("auto_apply"), "{notice}");
    assert!(notice.contains(REVIEW_POLICY), "{notice}");
    assert!(notice.contains("ruvi/agent/a-1"), "{notice}");
    assert_eq!(served.join().unwrap(), None);
    assert_eq!(reviews.since(&target), None);
}

#[tokio::test]
async fn deleted_file_only_turn_opens_walkthrough_with_risk_nodes() {
    let (sock, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(root.path().join("gone.rs"), "mine\n").unwrap();
    let prepared = json!({
        "base": "b".repeat(40),
        "head": "h".repeat(40),
        "plan": {
            "changes": [
                { "path": "gone.rs", "base": "y", "baseSha256": text_sha256(OLD), "delete": true },
            ],
            "leftOut": [],
            "skipped": { "symlinks": 0, "submodules": 0, "unsafePaths": 0, "other": 0 },
        },
        "walkthrough": {
            "title": "Walkthrough",
            "nodes": [
                { "id": "summary", "title": "Walkthrough", "target": { "kind": "none" } },
                { "id": "g", "title": "gone.rs", "body": "Removed.", "target": { "kind": "review", "file": "gone.rs" } },
            ],
        },
    });
    let (saved, heads) = std::sync::mpsc::channel();
    let served = daemon(sock.path(), REVIEW_POLICY, prepared, (1, saved));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (host, reviews, target) = (
        Host::new(tx),
        Reviews::default(),
        target(sock.path(), root.path()),
    );
    let run = tokio::spawn({
        let (host, reviews, target) = (host.clone(), reviews.clone(), target.clone());
        async move {
            after_turn(
                &host,
                &target,
                &reviews,
                |_, _| panic!("no review tab"),
                false,
            )
            .await
        }
    });
    let state = expect(&mut rx, methods::EDITOR_STATE).await;
    answer(&host, &state, &json!({ "buffers": [] }));
    let flow = expect(&mut rx, methods::UI_FLOW_OPEN).await;
    let node = &flow["params"]["nodes"][1];
    assert_eq!(node["kind"], "risk");
    assert_eq!(node["target"], json!({ "kind": "none" }));
    assert!(node["tags"].as_array().unwrap().contains(&json!("risk")));
    let body = node["body"].as_str().unwrap();
    assert!(body.contains("deleted; you changed it since"), "{body}");
    assert!(body.contains("`:harness open a-1`"), "{body}");
    answer(&host, &flow, &json!({ "flow": 1 }));
    let summary = run.await.unwrap().unwrap().unwrap();
    assert!(summary.contains("gone.rs: deleted"), "{summary}");
    assert_eq!(heads.recv().unwrap(), "h".repeat(40));
    served.join().unwrap();
}

#[tokio::test]
async fn held_only_turn_without_daemon_walkthrough_still_opens_risk_map() {
    let (sock, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let prepared = json!({
        "base": "b".repeat(40),
        "head": "h".repeat(40),
        "plan": {
            "changes": [],
            "leftOut": [{ "path": "logo\u{202e}.png", "reason": "binary" }],
            "skipped": { "symlinks": 1, "submodules": 0, "unsafePaths": 0, "other": 0 },
        },
        "walkthrough": null,
    });
    let (saved, heads) = std::sync::mpsc::channel();
    let served = daemon(sock.path(), REVIEW_POLICY, prepared, (1, saved));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (host, reviews, target) = (
        Host::new(tx),
        Reviews::default(),
        target(sock.path(), root.path()),
    );
    let run = tokio::spawn({
        let (host, reviews, target) = (host.clone(), reviews.clone(), target.clone());
        async move {
            after_turn(
                &host,
                &target,
                &reviews,
                |_, _| panic!("no review tab"),
                false,
            )
            .await
        }
    });
    let state = expect(&mut rx, methods::EDITOR_STATE).await;
    answer(&host, &state, &json!({ "buffers": [] }));
    let flow = expect(&mut rx, methods::UI_FLOW_OPEN).await;
    let nodes = flow["params"]["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 3);
    assert_eq!(nodes[1]["title"], "logo\\u202e.png");
    assert_eq!(nodes[1]["kind"], "risk");
    assert!(nodes[1]["body"].as_str().unwrap().contains("binary"));
    assert_eq!(nodes[2]["id"], "skipped");
    assert_eq!(nodes[2]["kind"], "risk");
    answer(&host, &flow, &json!({ "flow": 2 }));
    let summary = run.await.unwrap().unwrap().unwrap();
    assert!(summary.contains("logo\u{202e}.png: binary"), "{summary}");
    assert_eq!(heads.recv().unwrap(), "h".repeat(40));
    served.join().unwrap();
}
