//! The list of saved chats against a real daemon.

use std::sync::atomic::{AtomicUsize, Ordering};

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};

use super::*;
use crate::test_daemon::{Daemon, Ruvi};
use ruvi_plugin_sdk::protocol::methods as host_methods;

const VIEW: u64 = 5;

fn source(daemon: &Daemon) -> Source {
    Source {
        root: daemon.root(),
        socket: daemon.socket().into(),
        delete_key: "d".to_owned(),
        to_review: HashSet::new(),
        reviews: ReviewWaits::default(),
    }
}

fn text(line: &Value) -> String {
    let spans = line.as_array().unwrap().iter();
    spans.map(|s| s["text"].as_str().unwrap()).collect()
}

fn texts(view: &Value) -> Vec<String> {
    view["lines"].as_array().unwrap().iter().map(text).collect()
}

fn press(action: &str, line: usize) -> Value {
    json!({ "view": VIEW, "action": action, "line": line })
}

/// Spawns a scripted fake daemon socket whose answers depend on each request.
fn scripted_daemon(
    dir: &std::path::Path,
    handler: impl Fn(&Value) -> Value + Send + Sync + 'static,
) -> PathBuf {
    use std::io::{BufRead, BufReader, Write};
    let socket = dir.join(DEFAULT_SOCKET_NAME);
    let listener = DaemonSocket::bind(&socket).unwrap();
    let handler = Arc::new(handler);
    std::thread::spawn(move || {
        while let Ok(mut stream) = listener.accept() {
            let handler = Arc::clone(&handler);
            std::thread::spawn(move || {
                let mut line = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                if reader.read_line(&mut line).is_ok()
                    && let Ok(request) = serde_json::from_str::<Value>(&line)
                {
                    let answer = handler(&request);
                    let _ = writeln!(stream, "{answer}");
                }
            });
        }
    });
    socket
}

#[test]
fn an_age_is_in_the_largest_unit_that_fits() {
    let now = 10_000_000;
    let told = |ago| age(now - ago, now);
    assert_eq!(told(59), "just now");
    assert_eq!(told(60), "1 min ago");
    assert_eq!(told(59 * 60 + 59), "59 min ago");
    assert_eq!(told(3600), "1 h ago");
    assert_eq!(told(24 * 3600 - 1), "23 h ago");
    assert_eq!(told(29 * 24 * 3600), "29 d ago");
    // A clock that went back.
    assert_eq!(age(now + 5, now), "just now");
}

/// The parts stand in columns, and a title stays on its line.
#[test]
fn a_line_says_which_chat_it_is() {
    let chat = |id: &str, title: Option<&str>, running| Saved {
        id: id.to_owned(),
        title: title.map(str::to_owned),
        last_used: 0,
        running,
    };
    let chats = [
        chat("claude-10", Some("Fix\nthe \u{1b}[31mbug"), true),
        chat("b-1", None, false),
    ];
    let to_review = HashSet::new();
    let plain = json!({ "lines": lines(&chats, &to_review, 7200, None) });
    assert_eq!(
        texts(&plain),
        [
            "claude-10  running  Fix the [31mbug",
            "b-1        2 h ago  no message yet"
        ]
    );
    let to_review = HashSet::from(["b-1".to_owned()]);
    let marked = json!({ "lines": lines(&chats, &to_review, 7200, None) });
    assert_eq!(
        texts(&marked),
        [
            "claude-10  running             Fix the [31mbug",
            "b-1        2 h ago  to review  no message yet"
        ]
    );
}

/// Confirmation dialogs are fail-closed, omit destructive shortcuts, and stay
/// within Ruvi's dialog limits.
#[test]
fn delete_dialog_is_fail_closed_and_bounded() {
    let idle = Saved {
        id: "claude-1".to_owned(),
        title: Some("Fix\nthe \u{1b}[31mbug".to_owned()),
        last_used: 0,
        running: false,
    };
    let (dialog, choice) = delete_dialog(&idle, false);
    assert_eq!(choice, DELETE_CHOICE);
    assert_eq!(dialog.kind, ConfirmKind::Danger);
    assert_eq!(dialog.cancel_id.as_deref(), Some(CANCEL_CHOICE));
    assert_eq!(dialog.default_id.as_deref(), Some(CANCEL_CHOICE));
    assert_eq!(dialog.choices.len(), 2);
    assert_eq!(dialog.choices[0].id, CANCEL_CHOICE);
    assert_eq!(dialog.choices[0].label, "Cancel");
    assert_eq!(dialog.choices[1].id, DELETE_CHOICE);
    assert_eq!(dialog.choices[1].label, "Delete");
    assert_eq!(dialog.choices[1].shortcut, None);
    assert!(dialog.message.contains("claude-1"));
    assert!(dialog.message.contains("Fix the [31mbug"));
    assert!(dialog.message.contains("chat history and agent memory"));

    let running = Saved {
        id: "claude-2".to_owned(),
        title: None,
        last_used: 0,
        running: true,
    };
    let (dialog, choice) = delete_dialog(&running, true);
    assert_eq!(choice, STOP_AND_DELETE_CHOICE);
    assert_eq!(dialog.choices[1].label, "Stop and delete");
    assert_eq!(dialog.choices[1].shortcut, None);
    assert!(dialog.message.contains(crate::chats_view_rows::NO_MESSAGE));
    assert!(dialog.message.contains("currently running"));

    let huge = Saved {
        id: "claude-3".to_owned(),
        title: Some("x".repeat(DIALOG_MESSAGE_LIMIT * 2)),
        last_used: 0,
        running: false,
    };
    let (dialog, _) = delete_dialog(&huge, false);
    assert!(dialog.message.chars().count() <= DIALOG_MESSAGE_LIMIT);
    assert!(dialog.message.contains("claude-3"));
    assert!(dialog.message.contains(IDLE_DELETE_WARNING));
}

/// Pressing `d` opens a fail-closed confirmation dialog, blocks duplicate
/// actions while in flight, deletes on explicit confirmation, and closes the
/// window when the last chat is deleted.
#[tokio::test]
async fn a_key_deletes_the_chat_under_the_cursor() {
    let (daemon, mut ruvi) = (Daemon::new(), Ruvi::new());
    daemon.chat("claude-1", "Old", 7200);
    daemon.chat("claude-2", "New", 120);
    let (view, host) = (ChatsView::default(), ruvi.host.clone());
    let (shown, source) = (view.clone(), source(&daemon));
    let opening = tokio::spawn(async move { shown.show(&host, source).await });
    let open = ruvi.take(methods::UI_OPEN, &json!({ "view": VIEW })).await;
    opening.await.unwrap();
    assert_eq!(
        texts(&open),
        ["claude-2  2 min ago  New", "claude-1  2 h ago    Old"]
    );
    assert_eq!(open["keys"][1]["key"], "d");

    assert_eq!(view.key(&ruvi.host, &press(DELETE, 0)), None);
    // The second `d` of a `dd`, and `<CR>` while confirmation is in flight,
    // are ignored.
    assert_eq!(view.key(&ruvi.host, &press(DELETE, 1)), None);
    assert_eq!(view.key(&ruvi.host, &press(OPEN, 1)), None);

    let confirm = ruvi
        .take(
            host_methods::UI_CONFIRM,
            &json!({ "choice": DELETE_CHOICE }),
        )
        .await;
    assert_eq!(confirm["cancelId"], CANCEL_CHOICE);
    assert_eq!(confirm["choices"][0]["id"], CANCEL_CHOICE);
    assert_eq!(confirm["choices"][1]["id"], DELETE_CHOICE);
    assert!(confirm["choices"][1].get("shortcut").is_none());

    let update = ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(texts(&update), ["claude-1  2 h ago  Old"]);
    // Wait a tick for the spawned task's BusyGuard to drop.
    tokio::task::yield_now().await;
    assert!(ruvi.is_quiet());

    assert_eq!(view.key(&ruvi.host, &press(DELETE, 0)), None);
    ruvi.take(
        host_methods::UI_CONFIRM,
        &json!({ "choice": DELETE_CHOICE }),
    )
    .await;
    let closed = ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(closed["view"], VIEW);
    let host = ruvi.host.clone();
    let source = self::source(&daemon);
    let empty = tokio::spawn(async move { ChatsView::default().show(&host, source).await });
    let told = ruvi.take(host_methods::UI_NOTIFY, &Value::Null).await;
    empty.await.unwrap();
    assert_eq!(told["message"], NONE);
}

/// Choosing Cancel, closing the dialog, or an RPC error leaves the chat intact
/// and resets the in-flight guard.
#[tokio::test]
async fn cancel_or_escape_leaves_chat_intact_and_resets_guard() {
    let (daemon, mut ruvi) = (Daemon::new(), Ruvi::new());
    daemon.chat("claude-1", "Keep me", 120);
    let (view, host) = (ChatsView::default(), ruvi.host.clone());
    let (shown, source) = (view.clone(), source(&daemon));
    let opening = tokio::spawn(async move { shown.show(&host, source).await });
    ruvi.take(methods::UI_OPEN, &json!({ "view": VIEW })).await;
    opening.await.unwrap();

    // 1. Explicit Cancel.
    assert_eq!(view.key(&ruvi.host, &press(DELETE, 0)), None);
    ruvi.take(
        host_methods::UI_CONFIRM,
        &json!({ "choice": CANCEL_CHOICE }),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert!(ruvi.is_quiet());

    // 2. Escape / closed dialog (`choice: null`).
    assert_eq!(view.key(&ruvi.host, &press(DELETE, 0)), None);
    ruvi.take(host_methods::UI_CONFIRM, &json!({ "choice": null }))
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert!(ruvi.is_quiet());

    // Guard is reset and chat is still selectable with `<CR>`.
    let opened = view.key(&ruvi.host, &press(OPEN, 0));
    assert_eq!(opened.as_deref(), Some("claude-1"));
    ruvi.take(methods::UI_CLOSE, &Value::Null).await;
}

/// Selecting delete on a running chat prompts `Stop and delete` and calls
/// `chat/delete` with `stopIfRunning: true`.
#[tokio::test]
async fn running_chat_prompts_stop_and_delete() {
    let dir = tempfile::tempdir().unwrap();
    let seen_delete = Arc::new(Mutex::new(None::<Value>));
    let deleted = Arc::new(AtomicUsize::new(0));
    let seen_clone = Arc::clone(&seen_delete);
    let deleted_clone = Arc::clone(&deleted);
    let socket = scripted_daemon(dir.path(), move |req| {
        let id = &req["id"];
        match req["method"].as_str().unwrap() {
            "chat/list" => {
                let chats = if deleted_clone.load(Ordering::SeqCst) == 0 {
                    json!([{
                        "id": "claude-run",
                        "title": "Working",
                        "lastUsed": 100,
                        "running": true,
                    }])
                } else {
                    json!([])
                };
                json!({ "id": id, "result": { "chats": chats } })
            }
            "chat/delete" => {
                *seen_clone.lock().unwrap() = Some(req["params"].clone());
                deleted_clone.fetch_add(1, Ordering::SeqCst);
                json!({ "id": id, "result": { "deleted": "claude-run" } })
            }
            other => {
                json!({ "id": id, "error": { "code": -1, "message": format!("unexpected {other}") } })
            }
        }
    });

    let mut ruvi = Ruvi::new();
    let (view, host) = (ChatsView::default(), ruvi.host.clone());
    let src = Source {
        root: dir.path().to_path_buf(),
        socket: socket.into(),
        delete_key: "d".to_owned(),
        to_review: HashSet::new(),
        reviews: ReviewWaits::default(),
    };
    let shown = view.clone();
    let opening = tokio::spawn(async move { shown.show(&host, src).await });
    ruvi.take(methods::UI_OPEN, &json!({ "view": VIEW })).await;
    opening.await.unwrap();

    assert_eq!(view.key(&ruvi.host, &press(DELETE, 0)), None);
    let confirm = ruvi
        .take(
            host_methods::UI_CONFIRM,
            &json!({ "choice": STOP_AND_DELETE_CHOICE }),
        )
        .await;
    assert_eq!(confirm["choices"][1]["label"], "Stop and delete");
    assert_eq!(confirm["choices"][1]["id"], STOP_AND_DELETE_CHOICE);
    assert!(confirm["choices"][1].get("shortcut").is_none());

    let closed = ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(closed["view"], VIEW);
    let params = seen_delete.lock().unwrap().clone().unwrap();
    assert_eq!(params["id"], "claude-run");
    assert_eq!(params["stopIfRunning"], true);
}

/// If post-delete `chat/list` fails, `ChatsView` closes the stale float and
/// emits a clear warning without leaking filesystem paths.
#[tokio::test]
async fn post_delete_refresh_failure_warns_and_closes_stale_float() {
    let dir = tempfile::tempdir().unwrap();
    let list_calls = Arc::new(AtomicUsize::new(0));
    let list_calls_clone = Arc::clone(&list_calls);
    let socket = scripted_daemon(dir.path(), move |req| {
        let id = &req["id"];
        match req["method"].as_str().unwrap() {
            "chat/list" => {
                if list_calls_clone.fetch_add(1, Ordering::SeqCst) == 0 {
                    json!({
                        "id": id,
                        "result": {
                            "chats": [{
                                "id": "claude-1",
                                "title": "First",
                                "lastUsed": 100,
                                "running": false,
                            }]
                        }
                    })
                } else {
                    json!({
                        "id": id,
                        "error": { "code": -32000, "message": "daemon unavailable" }
                    })
                }
            }
            "chat/delete" => json!({ "id": id, "result": { "deleted": "claude-1" } }),
            other => {
                json!({ "id": id, "error": { "code": -1, "message": format!("unexpected {other}") } })
            }
        }
    });

    let mut ruvi = Ruvi::new();
    let (view, host) = (ChatsView::default(), ruvi.host.clone());
    let src = Source {
        root: dir.path().to_path_buf(),
        socket: socket.clone().into(),
        delete_key: "d".to_owned(),
        to_review: HashSet::new(),
        reviews: ReviewWaits::default(),
    };
    let shown = view.clone();
    let opening = tokio::spawn(async move { shown.show(&host, src).await });
    ruvi.take(methods::UI_OPEN, &json!({ "view": VIEW })).await;
    opening.await.unwrap();

    assert_eq!(view.key(&ruvi.host, &press(DELETE, 0)), None);
    ruvi.take(
        host_methods::UI_CONFIRM,
        &json!({ "choice": DELETE_CHOICE }),
    )
    .await;

    let closed = ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(closed["view"], VIEW);
    let notify = ruvi.take(host_methods::UI_NOTIFY, &Value::Null).await;
    assert_eq!(notify["level"], "warn");
    let msg = notify["message"].as_str().unwrap();
    assert!(msg.contains("claude-1"), "{msg}");
    assert!(msg.contains("refresh"), "{msg}");
    assert!(!msg.contains(&socket.display().to_string()), "{msg}");

    // Stale float is closed: pressing `<CR>` or `d` cannot act on stale rows.
    assert_eq!(view.key(&ruvi.host, &press(OPEN, 0)), None);
    assert_eq!(view.key(&ruvi.host, &press(DELETE, 0)), None);
}

/// `<CR>` names the chat and closes the window.
#[tokio::test]
async fn enter_goes_on_with_the_chat_under_the_cursor() {
    let (daemon, mut ruvi) = (Daemon::new(), Ruvi::new());
    daemon.chat("claude-1", "Old", 7200);
    let (view, host) = (ChatsView::default(), ruvi.host.clone());
    let (shown, source) = (view.clone(), source(&daemon));
    let opening = tokio::spawn(async move { shown.show(&host, source).await });
    ruvi.take(methods::UI_OPEN, &json!({ "view": VIEW })).await;
    opening.await.unwrap();
    assert_eq!(view.key(&ruvi.host, &press(OPEN, 7)), None);
    let id = view.key(&ruvi.host, &press(OPEN, 0));
    assert_eq!(id.as_deref(), Some("claude-1"));
    ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(view.key(&ruvi.host, &press(OPEN, 0)), None);
}

#[test]
fn a_long_title_is_cut_to_the_window() {
    let chats = [Saved {
        id: "claude-1".to_owned(),
        title: Some("Make the windows of the harness fit half the screen".to_owned()),
        last_used: 0,
        running: true,
    }];
    let lines = json!({ "lines": lines(&chats, &HashSet::new(), 7200, Some(40)) });
    let line = &texts(&lines)[0];
    assert_eq!(line, "claude-1  running  Make the windows of…");
    assert!(crate::fit::width(line) <= 40);
}
