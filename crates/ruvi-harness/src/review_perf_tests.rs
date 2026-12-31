//! Event-loop responsiveness and parity tests for [`crate::review`].

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use tokio::sync::mpsc;

use super::*;
use crate::review_io::{BufferIndex, MAX_EDITOR_TEXT_IN_FLIGHT};

fn test_target(id: &str, root: &Path, sock_dir: &Path) -> Target {
    Target {
        id: id.to_owned(),
        project_root: root.to_path_buf(),
        socket: sock_dir.join(DEFAULT_SOCKET_NAME).into(),
    }
}

fn work_for(target: Target, changes: Vec<Change>) -> Work {
    let plan = Plan {
        changes,
        ..Default::default()
    };
    Work {
        target,
        base: "b".repeat(40),
        head: "h".repeat(40),
        plan,
        title: None,
        of_team: false,
    }
}

/// Runs a minimal fake daemon serving one `review/prepare` and one `chat/reviewed`.
fn review_daemon(dir: &Path, prepared: Value) -> std::thread::JoinHandle<()> {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    std::thread::spawn(move || {
        let mut answered = 0;
        while answered < 3 {
            let stream = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 0 {
                let request: Value = serde_json::from_str(&line).unwrap();
                answered += 1;
                let result = match request["method"].as_str().unwrap() {
                    "daemon/status" => json!({ "writePolicy": REVIEW_POLICY }),
                    "review/prepare" => prepared.clone(),
                    "chat/reviewed" => json!({}),
                    other => panic!("unexpected call {other}"),
                };
                let reply = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
                writeln!(writer, "{reply}").unwrap();
                line.clear();
            }
        }
    })
}

/// Writes `file_count` files under `root` and builds matching `Change` + open buffer lists.
fn make_fixture(
    root: &Path,
    link_root: &Path,
    file_count: usize,
    file_bytes: usize,
    open_buffers: usize,
    matched_buffers: usize,
) -> (String, Vec<Change>, Vec<Value>) {
    let base_text = format!("{}\n", "a".repeat(file_bytes - 1));
    let new_text = format!("{}\n", "b".repeat(file_bytes - 1));
    let base_sha = text_sha256(&base_text);

    let mut changes = Vec::with_capacity(file_count);
    for i in 0..file_count {
        let rel = format!("src/file_{i:03}.rs");
        let full = root.join(&rel);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, &base_text).unwrap();
        changes.push(Change {
            path: rel,
            base_sha256: Some(base_sha.clone()),
            text: Some(new_text.clone()),
            delete: false,
        });
    }

    let mut buffers = Vec::with_capacity(open_buffers);
    for i in 0..open_buffers {
        let path = if i < matched_buffers {
            link_root.join(format!("src/file_{i:03}.rs"))
        } else {
            let extra = root.join(format!("extra/open_{i:03}.rs"));
            std::fs::create_dir_all(extra.parent().unwrap()).unwrap();
            std::fs::write(&extra, "// unrelated\n").unwrap();
            extra
        };
        buffers.push(json!({ "buffer": (i + 1) as u64, "path": path }));
    }
    (base_text, changes, buffers)
}

#[tokio::test(flavor = "current_thread")]
async fn after_turn_keeps_heartbeat_and_concurrent_host_messages_moving() {
    let (sock, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let link_dir = tempfile::tempdir().unwrap();
    let link_root = link_dir.path().join("workspace-link");
    std::os::unix::fs::symlink(root.path(), &link_root).unwrap();

    let file_count = 40;
    let (base_text, changes, buffers) =
        make_fixture(root.path(), &link_root, file_count, 32 * 1024, 16, 16);
    let wire_changes: Vec<Value> = changes
        .iter()
        .map(|c| {
            json!({
                "path": c.path,
                "base": "x",
                "baseSha256": c.base_sha256,
                "text": c.text,
            })
        })
        .collect();
    let prepared = json!({
        "base": "b".repeat(40),
        "head": "h".repeat(40),
        "plan": {
            "changes": wire_changes,
            "leftOut": [],
            "skipped": { "symlinks": 0, "submodules": 0, "unsafePaths": 0, "other": 0 },
        },
        "walkthrough": null,
    });

    let served = review_daemon(sock.path(), prepared);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let reviews = Reviews::default();
    let target = test_target("resp-1", root.path(), sock.path());

    let (done, ticks, concurrent_msgs) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
    );

    let heartbeat = tokio::spawn({
        let (done, ticks, host) = (Arc::clone(&done), Arc::clone(&ticks), host.clone());
        async move {
            let mut interval = tokio::time::interval(Duration::from_millis(2));
            while !done.load(Ordering::Relaxed) {
                interval.tick().await;
                ticks.fetch_add(1, Ordering::Relaxed);
                host.notify(methods::LOG, &json!({ "message": "tick", "level": "info" }));
            }
        }
    });

    let responder = tokio::spawn({
        let (host, concurrent_msgs) = (host.clone(), Arc::clone(&concurrent_msgs));
        async move {
            while let Some(msg) = rx.recv().await {
                match msg["method"].as_str().unwrap_or_default() {
                    methods::LOG => {
                        concurrent_msgs.fetch_add(1, Ordering::Relaxed);
                    }
                    methods::EDITOR_STATE => host.complete(&json!({
                        "jsonrpc": "2.0",
                        "id": msg["id"],
                        "result": { "buffers": buffers },
                    })),
                    methods::EDITOR_TEXT => {
                        let (host, text) = (host.clone(), base_text.clone());
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(4)).await;
                            host.complete(&json!({
                                "jsonrpc": "2.0",
                                "id": msg["id"],
                                "result": { "text": text, "version": 3 },
                            }));
                        });
                    }
                    methods::REVIEW_PROPOSE => {
                        let proposed = msg["params"]["changes"].as_array().unwrap().len();
                        assert_eq!(proposed, file_count);
                        host.complete(&json!({
                            "jsonrpc": "2.0",
                            "id": msg["id"],
                            "result": { "review": 11 },
                        }));
                        break;
                    }
                    _ => {}
                }
            }
        }
    });

    let outcome = after_turn(&host, &target, &reviews, |id, _| assert_eq!(id, 11), false).await;
    done.store(true, Ordering::Relaxed);
    heartbeat.await.unwrap();
    responder.await.unwrap();
    served.join().unwrap();

    assert_eq!(outcome, Ok(None));
    assert!(ticks.load(Ordering::Relaxed) >= 2);
    assert!(concurrent_msgs.load(Ordering::Relaxed) >= 2);
}

#[test]
fn buffer_index_preserves_symlink_matching_and_first_buffer_precedence() {
    let root = tempfile::tempdir().unwrap();
    let link_dir = tempfile::tempdir().unwrap();
    let link_root = link_dir.path().join("link");
    std::os::unix::fs::symlink(root.path(), &link_root).unwrap();

    let real_file = root.path().join("a.rs");
    let link_file = link_root.join("a.rs");
    std::fs::write(&real_file, "fn a() {}\n").unwrap();

    let open = |buffer, path, modified| OpenBuffer {
        buffer,
        path,
        modified,
    };

    // Earlier canonical match (index 0) must beat a later literal match (index 1),
    // matching `buffers.iter().find(|b| same(&b.path))`.
    let buffers = vec![
        open(10, real_file.clone(), false),
        open(20, link_file.clone(), true),
    ];
    let index = BufferIndex::build(&buffers);
    assert_eq!(index.find(&link_file), Some(0));
    assert_eq!(index.find(&real_file), Some(0));

    // Reversed order: symlink buffer is first, so both paths resolve to index 0.
    let reversed = vec![buffers[1].clone(), buffers[0].clone()];
    let reversed_index = BufferIndex::build(&reversed);
    assert_eq!(reversed_index.find(&real_file), Some(0));
    assert_eq!(reversed_index.find(&link_file), Some(0));

    // Unsaved new buffer (nonexistent on disk) still matches by exact path.
    let missing = root.path().join("unsaved.rs");
    let with_missing = vec![open(30, real_file, false), open(40, missing.clone(), true)];
    let missing_index = BufferIndex::build(&with_missing);
    assert_eq!(missing_index.find(&missing), Some(1));
}

#[tokio::test(flavor = "current_thread")]
async fn out_of_order_editor_text_preserves_plan_order_and_bounds_concurrency() {
    let root = tempfile::tempdir().unwrap();
    let link_dir = tempfile::tempdir().unwrap();
    let link_root = link_dir.path().join("link");
    std::os::unix::fs::symlink(root.path(), &link_root).unwrap();

    let count = MAX_EDITOR_TEXT_IN_FLIGHT + 8;
    let mut changes = Vec::with_capacity(count);
    let mut buffers = Vec::with_capacity(count);
    for i in 0..count {
        let rel = format!("f_{i:02}.rs");
        let base = format!("fn f_{i}() {{}}\n");
        std::fs::write(root.path().join(&rel), &base).unwrap();
        changes.push(Change {
            path: rel.clone(),
            base_sha256: Some(text_sha256(&base)),
            text: Some(format!("fn f_{i}() {{ 1 }}\n")),
            delete: false,
        });
        buffers.push(json!({ "buffer": (i + 1) as u64, "path": link_root.join(&rel) }));
    }

    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let target = test_target("order-1", root.path(), root.path());

    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let responder = tokio::spawn({
        let (host, in_flight, max_in_flight) = (
            host.clone(),
            Arc::clone(&in_flight),
            Arc::clone(&max_in_flight),
        );
        async move {
            while let Some(req) = rx.recv().await {
                match req["method"].as_str().unwrap_or_default() {
                    methods::EDITOR_STATE => host.complete(&json!({
                        "jsonrpc": "2.0",
                        "id": req["id"],
                        "result": { "buffers": buffers },
                    })),
                    methods::EDITOR_TEXT => {
                        let cur = in_flight.fetch_add(1, Ordering::Relaxed) + 1;
                        max_in_flight.fetch_max(cur, Ordering::Relaxed);
                        let buffer = req["params"]["buffer"].as_u64().unwrap();
                        let delay_ms = (count as u64 + 1).saturating_sub(buffer) * 2;
                        let (host, in_flight) = (host.clone(), Arc::clone(&in_flight));
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                            in_flight.fetch_sub(1, Ordering::Relaxed);
                            let idx = buffer - 1;
                            host.complete(&json!({
                                "jsonrpc": "2.0",
                                "id": req["id"],
                                "result": { "text": format!("fn f_{idx}() {{}}\n"), "version": buffer * 10 },
                            }));
                        });
                    }
                    _ => {}
                }
            }
        }
    });

    let review = assemble_review(&host, &work_for(target, changes), None)
        .await
        .unwrap();
    responder.abort();
    let _ = responder.await;

    let observed_max = max_in_flight.load(Ordering::Relaxed);
    assert!(observed_max > 1, "expected concurrent EDITOR_TEXT fetches");
    assert!(observed_max <= MAX_EDITOR_TEXT_IN_FLIGHT);
    let proposed_buffers: Vec<u64> = review
        .proposed
        .iter()
        .map(|entry| entry["buffer"].as_u64().unwrap())
        .collect();
    assert_eq!(proposed_buffers, (1..=count as u64).collect::<Vec<_>>());
}

#[test]
fn streaming_byte_counter_matches_to_string_and_enforces_exact_budget() {
    let samples = [
        json!({ "path": "/p/a.rs", "edits": [{ "start": { "line": 0, "col": 0 }, "end": { "line": 1, "col": 0 }, "text": "hello\n" }] }),
        json!({ "buffer": 7, "version": 42, "edits": [{ "start": { "line": 0, "col": 0 }, "end": { "line": 2, "col": 3 }, "text": "çé🦀\"\\\t\n\u{0000}" }] }),
    ];
    for sample in &samples {
        assert_eq!(json_byte_len(sample), sample.to_string().len());
    }

    let probe = json!({
        "path": "/p/exact.rs",
        "edits": [{ "start": { "line": 0, "col": 0 }, "end": { "line": 0, "col": 0 }, "text": "" }],
    });
    let overhead = probe.to_string().len();
    let exact_text = "x".repeat(PROPOSE_BUDGET_BYTES - overhead);

    let mut fits = Review::default();
    let _ = fits.classify_change(
        Path::new("/p"),
        Change {
            path: "exact.rs".to_owned(),
            base_sha256: None,
            text: Some(exact_text.clone()),
            delete: false,
        },
        Current::Missing,
    );
    assert_eq!(fits.proposed.len(), 1);
    assert_eq!(fits.held, Vec::<(String, String)>::new());
    assert_eq!(fits.proposed[0].to_string().len(), PROPOSE_BUDGET_BYTES);

    let mut over = Review::default();
    let _ = over.classify_change(
        Path::new("/p"),
        Change {
            path: "exact.rs".to_owned(),
            base_sha256: None,
            text: Some(format!("{exact_text}y")),
            delete: false,
        },
        Current::Missing,
    );
    assert_eq!(over.proposed, Vec::<Value>::new());
    assert_eq!(
        over.held,
        vec![("exact.rs".to_owned(), "the review is full".to_owned())]
    );
}
