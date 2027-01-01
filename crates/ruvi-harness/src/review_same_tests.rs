//! A turn whose work the user already has: no review of nothing, and never a
//! change that goes unseen.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use tokio::sync::mpsc;

use super::*;

const ACCEPTED: &str = "one\ntwo\n";
const REJECTED: &str = "one\n2\n";
const OTHER: &str = "one\ntwo\nthree\n";
const REVIEW: u64 = 5;

/// Answers each call of the harness; a join gives `joined`.
fn daemon(dir: &Path, prepared: Value, joined: &'static str) {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    std::thread::spawn(move || {
        while let Ok(stream) = listener.accept() {
            let mut writer = stream.try_clone().unwrap();
            let mut line = String::new();
            BufReader::new(stream).read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let result = match request["method"].as_str().unwrap() {
                "daemon/status" => json!({ "writePolicy": REVIEW_POLICY }),
                "review/prepare" => prepared.clone(),
                "review/join" => {
                    let files = request["params"]["files"].as_array().unwrap().iter();
                    let results = files.map(
                        |file| json!({ "path": file["path"], "outcome": "joined", "text": joined }),
                    );
                    json!({ "results": results.collect::<Vec<_>>() })
                }
                _ => json!({}),
            };
            let reply = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
            writeln!(writer, "{reply}").unwrap();
        }
    });
}

fn change(path: &str, base: Option<&str>, text: &str) -> Value {
    json!({ "path": path, "baseSha256": base.map(text_sha256), "text": text })
}

fn deletion(path: &str, base: &str) -> Value {
    json!({ "path": path, "baseSha256": text_sha256(base), "delete": true })
}

/// How a turn ended.
struct End {
    /// What Ruvi was asked to propose, if anything.
    proposed: Option<Value>,
    /// The nodes of the map, if one opened.
    nodes: Vec<Value>,
    /// What the chat says when no review opened.
    said: Option<String>,
    reviews: Reviews,
    target: Target,
    host: Host,
    ruvi: mpsc::UnboundedReceiver<Value>,
    _dirs: [tempfile::TempDir; 2],
}

/// A turn that did `plan`, while the user has `files`. `open` are the changes
/// of a review of the same project that waits. What `plan` has besides the
/// plan is part of what the daemon prepared.
async fn turn(files: &[(&str, &str)], plan: Value, joined: &'static str, open: Value) -> End {
    let (sock, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for (path, text) in files {
        std::fs::write(root.path().join(path), text).unwrap();
    }
    let nodes: Vec<Value> = plan["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|change| {
            json!({
                "id": change["path"], "title": change["path"], "body": "Changed.",
                "target": { "kind": "review", "file": change["path"] },
            })
        })
        .collect();
    let (again, mut prepared) = (plan["again"] == true, plan.clone());
    let more = json!({
        "base": "b".repeat(40), "head": "h".repeat(40), "plan": plan,
        "walkthrough": { "title": "Walkthrough", "nodes": nodes },
    });
    for (name, value) in more.as_object().unwrap() {
        prepared[name] = value.clone();
    }
    daemon(sock.path(), prepared, joined);
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    let (host, reviews) = (Host::new(tx), Reviews::default());
    let target = Target {
        id: "a-1".to_owned(),
        project_root: root.path().to_path_buf(),
        socket: sock.path().join(DEFAULT_SOCKET_NAME).into(),
    };
    if !open.is_null() {
        let work = Work {
            target: target.clone(),
            base: "a".repeat(40),
            head: "b".repeat(40),
            plan: serde_json::from_value(json!({ "changes": open })).unwrap(),
            title: None,
            of_team: false,
        };
        let of = (Arc::new(work), Review::default());
        reviews.opened(REVIEW - 1, of, Pull::default());
    }
    let own = (host.clone(), target.clone(), reviews.clone());
    let run = after_turn(&own.0, &own.1, &own.2, |_, _| (), again);
    tokio::pin!(run);
    let (mut proposed, mut nodes) = (None, Vec::new());
    let said = loop {
        tokio::select! {
            said = &mut run => break said.unwrap(),
            Some(request) = rx.recv() => {
                let result = match request["method"].as_str().unwrap() {
                    methods::EDITOR_STATE => json!({ "buffers": [] }),
                    methods::REVIEW_PROPOSE => {
                        proposed = Some(request["params"].clone());
                        json!({ "review": REVIEW })
                    }
                    methods::UI_FLOW_OPEN => {
                        nodes = nodes_of(&request["params"]);
                        json!({ "flow": 1 })
                    }
                    _ => Value::Null,
                };
                host.complete(&json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }));
            }
        }
    };
    End {
        proposed,
        nodes,
        said,
        reviews,
        target,
        host,
        ruvi: rx,
        _dirs: [sock, root],
    }
}

/// Regression: the agent wrote back the text the user had accepted, after a
/// rejected change, and got a review with nothing to accept.
#[tokio::test]
async fn work_the_user_already_has_opens_no_review_and_the_chat_says_so() {
    let plan = json!({ "changes": [
        change("README.md", Some(REJECTED), ACCEPTED),
        change("new.md", None, OTHER),
        deletion("gone.md", ACCEPTED),
    ] });
    let files = [("README.md", ACCEPTED), ("new.md", OTHER)];
    let end = turn(&files, plan, "never joined", Value::Null).await;
    assert_eq!(end.proposed, None);
    assert_eq!(end.said.as_deref(), Some(NOTHING_NEW));
    // The next review holds only later work.
    assert_eq!(end.reviews.since(&end.target), Some("h".repeat(40)));
}

/// The join can also end in the user's own text: they kept a line of theirs,
/// and the agent took back the only one that differed.
#[tokio::test]
async fn a_join_that_changes_nothing_opens_no_review() {
    let plan = json!({ "changes": [change("a.md", Some(REJECTED), ACCEPTED)] });
    let end = turn(&[("a.md", OTHER)], plan, OTHER, Value::Null).await;
    assert_eq!(end.proposed, None);
    assert_eq!(end.said.as_deref(), Some(NOTHING_NEW));
}

#[tokio::test]
async fn only_the_files_that_differ_are_in_the_review() {
    let plan = json!({ "changes": [
        change("same.md", Some(REJECTED), ACCEPTED),
        change("a.md", Some(ACCEPTED), OTHER),
        // Nothing in it, but the user has no such file.
        change("empty.md", None, ""),
        deletion("old.md", ACCEPTED),
    ] });
    let files = [
        ("same.md", ACCEPTED),
        ("a.md", ACCEPTED),
        ("old.md", ACCEPTED),
    ];
    let end = turn(&files, plan, "never joined", Value::Null).await;
    let changes = end.proposed.unwrap()["changes"].clone();
    let names = changes.as_array().unwrap().iter().map(|change| {
        let path = Path::new(change["path"].as_str().unwrap());
        path.file_name().unwrap().to_str().unwrap().to_owned()
    });
    assert_eq!(names.collect::<Vec<_>>(), ["a.md", "empty.md", "old.md"]);
    assert_eq!(end.nodes[0]["target"], json!({ "kind": "none" }));
    assert_eq!(
        end.nodes[0]["body"],
        "Changed.\nNot in the review: your file has this text already."
    );
    assert_eq!(end.said, None);
}

/// Files that can only be copied by hand are still told of.
#[tokio::test]
async fn what_stays_out_is_told_even_when_the_rest_is_the_same() {
    let plan = json!({
        "changes": [change("same.md", Some(REJECTED), ACCEPTED)],
        "leftOut": [{ "path": "run.sh", "reason": "permissions" }],
    });
    let end = turn(&[("same.md", ACCEPTED)], plan, "never joined", Value::Null).await;
    assert_eq!(end.proposed, None);
    let said = end.said.unwrap();
    assert!(
        said.contains("- run.sh: only its permissions changed"),
        "{said}"
    );
    assert!(!said.contains(NOTHING_NEW), "{said}");
}

/// The agent took back what an open review proposes. Once the user accepts
/// that one, their file differs from the agent's, so this work must stay.
#[tokio::test]
async fn work_that_an_open_review_would_change_is_shown() {
    let plan = json!({ "changes": [change("a.md", Some(REJECTED), ACCEPTED)] });
    let open = json!([change("a.md", Some(ACCEPTED), REJECTED)]);
    let mut end = turn(&[("a.md", ACCEPTED)], plan.clone(), "never joined", open).await;
    let proposed = end.proposed.unwrap();
    let path = end.target.project_root.join("a.md");
    assert_eq!(proposed["changes"], json!([{ "path": path, "edits": [] }]));
    assert_eq!(proposed["description"], NOTHING_YET);
    // A map that points at no review would open over what the user sees.
    let target = json!({ "kind": "review", "file": "a.md", "review": REVIEW });
    assert_eq!(end.nodes[0]["target"], target);

    // The user accepts the older one, and this one shows the way back.
    std::fs::write(&path, REJECTED).unwrap();
    let hunks = json!([{ "path": path, "acceptedHunks": 1 }]);
    let accepted = json!({ "review": REVIEW - 1, "applied": hunks });
    end.reviews
        .proposed(&end.target, REVIEW - 1, "a", "b".repeat(40))
        .await;
    end.reviews.resolved(&end.host, &accepted);
    let update = loop {
        let request = end.ruvi.recv().await.unwrap();
        // One without changes only says what its pull request is called.
        let of_files = request["params"]["changes"] != json!([]);
        if request["method"] == methods::REVIEW_UPDATE && of_files {
            break request["params"].clone();
        }
        let result = json!({ "buffers": [] });
        end.host
            .complete(&json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }));
    };
    assert_eq!(update["review"], REVIEW);
    assert_eq!(update["changes"][0]["edits"][0]["text"], ACCEPTED);

    let elsewhere = json!([change("b.md", Some(ACCEPTED), REJECTED)]);
    let end = turn(&[("a.md", ACCEPTED)], plan, "never joined", elsewhere).await;
    assert_eq!(end.proposed, None);
}

/// The agent wrote back what the user accepted for the pull request, which
/// their files don't have.
#[test]
fn work_that_the_pull_request_has_is_not_said_to_be_in_the_files() {
    let mut review = Review::default();
    review.from_pull.insert("a.md".to_owned());
    let there = Current::of(Some(ACCEPTED.to_owned()));
    assert!(review.has_already("a.md", &there, ACCEPTED));
    let target = Target {
        id: "a-1".to_owned(),
        project_root: "/p".into(),
        socket: Path::new("/p/socket").into(),
    };
    let work = Work {
        target,
        base: String::new(),
        head: String::new(),
        plan: Plan::default(),
        title: None,
        of_team: false,
    };
    assert_eq!(work.summary(&review).as_deref(), Some(NOTHING_NEW_THERE));
    assert!(review.gone[0].1.contains("pull request"));
}

/// Only work that a chat just did goes out before it is read.
#[tokio::test]
async fn a_teams_work_and_a_review_from_before_are_never_sent_unread() {
    let direct = async |more: Value| {
        let mut plan = json!({ "changes": [change("a.rs", Some("a\n"), "b\n")] });
        for (name, value) in more.as_object().unwrap() {
            plan[name] = value.clone();
        }
        let end = turn(&[("a.rs", "a\n")], plan, "", Value::Null).await;
        end.reviews.tests.waiting(REVIEW).unwrap().pull.direct
    };
    let asked = json!({ "forPullRequest": true });
    assert_eq!(direct(asked).await, Direct::AfterTests);
    let explained = json!({ "forPullRequest": true, "explain": true });
    assert_eq!(direct(explained).await, Direct::AfterWords);
    assert_eq!(direct(json!({})).await, Direct::No);
    let team = json!({ "forPullRequest": true, "ofTeam": true });
    assert_eq!(direct(team).await, Direct::No);
    let again = json!({ "forPullRequest": true, "again": true });
    assert_eq!(direct(again).await, Direct::No);
}
