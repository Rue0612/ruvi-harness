//! The chat tab against a fake Ruvi (the host channel) and a fake daemon
//! (a real `daemon.sock` served by a test thread).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::thread::JoinHandle;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};

use tokio::sync::mpsc;

use super::*;

const ID: &str = "a-1";
const TAB: u64 = 1;
const INPUT: u64 = 3;

fn target(dir: &Path) -> Target {
    Target {
        id: ID.to_owned(),
        project_root: PathBuf::from("/p"),
        socket: dir.join(DEFAULT_SOCKET_NAME),
    }
}

/// The next message to Ruvi, which must be a `method` request or notice.
async fn expect(rx: &mut mpsc::UnboundedReceiver<Value>, method: &str) -> Value {
    let message = rx.recv().await.unwrap();
    assert_eq!(message["method"], method, "{message}");
    message
}

/// Ruvi's answer to `request`.
fn answer(host: &Host, request: &Value, result: &Value) {
    host.complete(&json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }));
}

/// Takes the next call to the chat, answers it, and returns its method and
/// parameters.
async fn shown(host: &Host, rx: &mut mpsc::UnboundedReceiver<Value>) -> (String, Value) {
    let call = rx.recv().await.unwrap();
    assert_eq!(call["params"]["tab"], TAB, "{call}");
    answer(host, &call, &Value::Null);
    let method = call["method"].as_str().unwrap().to_owned();
    (method, call["params"].clone())
}

/// Takes the next call, which must add a `kind` block, and returns its text.
async fn block(host: &Host, rx: &mut mpsc::UnboundedReceiver<Value>, kind: &str) -> String {
    let (method, params) = shown(host, rx).await;
    assert_eq!(method, methods::CHAT_APPEND, "{params}");
    assert_eq!(params["blocks"][0]["kind"], kind, "{params}");
    params["blocks"][0]["text"].as_str().unwrap().to_owned()
}

/// Takes the next call, which must say what waits, and returns it.
async fn waiting(host: &Host, rx: &mut mpsc::UnboundedReceiver<Value>) -> Value {
    let (method, params) = shown(host, rx).await;
    assert_eq!(method, methods::CHAT_PENDING, "{params}");
    params["blocks"].clone()
}

/// Answers the turn's `editor/diagnostics` read with `list` and returns the
/// block with the user's message, shown meanwhile: the two go out from
/// separate tasks, so in either order.
async fn turn_start(host: &Host, rx: &mut mpsc::UnboundedReceiver<Value>, list: &Value) -> String {
    let mut echo = None;
    for _ in 0..2 {
        let message = rx.recv().await.unwrap();
        if message["method"] == methods::EDITOR_DIAGNOSTICS {
            assert_eq!(message["params"], json!({}));
            answer(host, &message, &json!({ "diagnostics": list }));
        } else {
            assert_eq!(message["method"], methods::CHAT_APPEND, "{message}");
            answer(host, &message, &Value::Null);
            let block = &message["params"]["blocks"][0];
            assert_eq!(block["kind"], "user");
            echo = block["text"].as_str().map(str::to_owned);
        }
    }
    echo.unwrap()
}

/// Answers one daemon connection: its request and a writer.
type Handler = Box<dyn FnOnce(&Value, &mut UnixStream) + Send>;

/// A daemon that serves one connection per handler and gives each the request
/// and a writer. A connection gets the handler registered for its JSON-RPC
/// method, never one picked by connection order: connections from separate
/// tasks race, so their accept order is not the order of the calls.
fn daemon(dir: &Path, handlers: Vec<(&'static str, Handler)>) -> JoinHandle<()> {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    let handlers = Arc::new(Mutex::new(handlers));
    std::thread::spawn(move || {
        // One thread per connection: a turn may wait for a later call.
        let count = handlers.lock().unwrap().len();
        let served: Vec<JoinHandle<()>> = (0..count)
            .map(|_| {
                let (stream, _) = listener.accept_verified().unwrap();
                let handlers = Arc::clone(&handlers);
                std::thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let mut line = String::new();
                    BufReader::new(stream).read_line(&mut line).unwrap();
                    let request: Value = serde_json::from_str(&line).unwrap();
                    let method = request["method"].as_str().unwrap().to_owned();
                    let handler = {
                        let mut pending = handlers.lock().unwrap();
                        let at = pending.iter().position(|(m, _)| *m == method);
                        pending.remove(at.unwrap_or_else(|| panic!("unexpected call {method}")))
                    };
                    (handler.1)(&request, &mut writer);
                })
            })
            .collect();
        for connection in served {
            connection.join().unwrap();
        }
    })
}

fn reply(writer: &mut UnixStream, request: &Value, result: &Value) {
    let message = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
    writeln!(writer, "{message}").unwrap();
}

/// Opens a chat through the fake Ruvi, answering its three requests.
async fn open_chat(dir: &Path) -> (Host, mpsc::UnboundedReceiver<Value>, Chats) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (host, chats) = (Host::new(tx), Chats::default());
    let opening = tokio::spawn({
        let (host, chats, target) = (host.clone(), chats.clone(), target(dir));
        let worktree = dir.join("wt");
        async move { open(&host, &chats, target, worktree).await }
    });
    // A tab of its own with the input docked in it: never a split or panel
    // (decision 0005, Ruvi decision 0032).
    let tab = expect(&mut rx, methods::TAB_OPEN).await;
    let root = dir.join("wt");
    assert_eq!(
        tab["params"],
        json!({ "root": root, "title": "Chat a-1", "chat": true })
    );
    answer(&host, &tab, &json!({ "tab": TAB }));
    let input = expect(&mut rx, methods::UI_INPUT_OPEN).await;
    assert_eq!(input["params"]["tab"], TAB);
    assert_eq!(input["params"]["prompt"], INPUT_PROMPT);
    answer(&host, &input, &json!({ "input": INPUT }));
    let probe = expect(&mut rx, methods::CHAT_PENDING).await;
    assert_eq!(probe["params"], json!({ "tab": TAB, "blocks": [] }));
    answer(&host, &probe, &Value::Null);
    assert_eq!(
        opening.await.unwrap().unwrap(),
        "a-1: chat opened in a new tab"
    );
    (host, rx, chats)
}

/// A Ruvi without the chat view opens a plain tab: the chat says so instead
/// of staying blank.
#[tokio::test]
async fn open_fails_without_the_chat_view() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (host, chats) = (Host::new(tx), Chats::default());
    let dir = tempfile::tempdir().unwrap();
    let opening = tokio::spawn({
        let (host, chats, target) = (host.clone(), chats.clone(), target(dir.path()));
        async move { open(&host, &chats, target, PathBuf::from("/wt")).await }
    });
    let tab = expect(&mut rx, methods::TAB_OPEN).await;
    answer(&host, &tab, &json!({ "tab": TAB }));
    let input = expect(&mut rx, methods::UI_INPUT_OPEN).await;
    answer(&host, &input, &json!({ "input": INPUT }));
    let probe = expect(&mut rx, methods::CHAT_PENDING).await;
    let error = json!({ "code": METHOD_NOT_FOUND, "message": "unknown method" });
    host.complete(&json!({ "jsonrpc": "2.0", "id": probe["id"], "error": error }));
    assert_eq!(opening.await.unwrap().unwrap_err().message, OLD_RUVI);
    assert!(chats.lock().is_empty());
}

/// A submitted line is shown, sent as one `agent/prompt` with tool asks on
/// and the editor's diagnostics read just before, and the turn's own output
/// is streamed in order; another agent's output on the same connection is
/// dropped.
#[tokio::test]
async fn submit_prompts_the_agent_and_streams_its_output() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![(
            "agent/prompt",
            Box::new(|request, writer| {
                assert_eq!(request["method"], "agent/prompt");
                assert_eq!(
                    request["params"],
                    json!({ "repoPath": "/p", "id": ID, "prompt": "hi there", "confirm": true,
                        "diagnostics": [{ "message": "m" }] })
                );
                for (id, text) in [(ID, "Hel"), ("b-2", "not mine"), (ID, "lo")] {
                    let note = json!({ "jsonrpc": "2.0", "method": "agent/output",
                    "params": { "id": id, "turn": 1, "kind": "text", "text": text } });
                    writeln!(writer, "{note}").unwrap();
                }
                let result = json!({ "text": "Hello", "report": { "stop_reason": "end_turn" } });
                reply(writer, request, &result);
            }),
        )],
    );
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": " hi there\n" }));
    let list = json!([{ "message": "m" }]);
    assert_eq!(turn_start(&host, &mut rx, &list).await, "hi there");
    assert_eq!(block(&host, &mut rx, "agent").await, "Hel");
    let (method, write) = shown(&host, &mut rx).await;
    assert_eq!(method, methods::CHAT_WRITE);
    assert_eq!(write["text"], "lo");
    assert_eq!(block(&host, &mut rx, "turn_meta").await, "a-1 · turn ended");
    served.join().unwrap();
}

/// Empty lines and inputs of no chat send nothing.
#[tokio::test]
async fn blank_or_unknown_submits_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "  \n" }));
    chats.submit(&host, json!({ "input": INPUT + 1, "text": "hi" }));
    chats.submit(&host, json!({ "input": "bad" }));
    assert!(rx.try_recv().is_err());
}

/// One turn at a time per chat: a second line while the agent works is
/// refused in the chat. Closing the tab mid-turn cancels the turn, so
/// the agent does not keep working unseen.
#[tokio::test]
async fn busy_chats_refuse_and_closing_mid_turn_cancels() {
    let dir = tempfile::tempdir().unwrap();
    let (cancelled_tx, cancelled_rx) = std::sync::mpsc::channel::<()>();
    let served = daemon(
        dir.path(),
        vec![
            (
                "agent/prompt",
                Box::new(move |prompt, writer| {
                    assert_eq!(prompt["method"], "agent/prompt");
                    // The turn ends only once the cancel came in.
                    cancelled_rx.recv().unwrap();
                    reply(
                        writer,
                        prompt,
                        &json!({ "report": { "stop_reason": "cancelled" } }),
                    );
                }),
            ),
            (
                "agent/cancel",
                Box::new(move |cancel, writer| {
                    assert_eq!(cancel["method"], "agent/cancel");
                    assert_eq!(cancel["params"], json!({ "repoPath": "/p", "id": ID }));
                    reply(writer, cancel, &json!({ "cancelled": ID }));
                    cancelled_tx.send(()).unwrap();
                }),
            ),
        ],
    );
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "first" }));
    assert_eq!(turn_start(&host, &mut rx, &json!([])).await, "first");
    chats.submit(&host, json!({ "input": INPUT, "text": "second" }));
    let busy = block(&host, &mut rx, "notice").await;
    assert!(busy.starts_with("busy: "), "{busy}");
    chats.closed(json!({ "input": INPUT }));
    assert!(chats.lock().is_empty());
    served.join().unwrap();
}

/// Answers `agent/prompt` with an error.
fn fail(request: &Value, writer: &mut UnixStream) {
    let error = json!({ "jsonrpc": "2.0", "id": request["id"],
        "error": { "code": -32000, "message": "no driver" } });
    writeln!(writer, "{error}").unwrap();
}

/// A failed turn waits in the chat until the user opens it or writes again.
#[tokio::test]
async fn a_failed_turn_waits_until_seen_or_retried() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![
            ("agent/prompt", Box::new(fail)),
            ("agent/prompt", Box::new(fail)),
        ],
    );
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    let submit = json!({ "input": INPUT, "text": "go" });
    chats.submit(&host, submit.clone());
    turn_start(&host, &mut rx, &json!([])).await;
    let error = block(&host, &mut rx, "notice").await;
    assert!(error.starts_with("error: "), "{error}");
    assert_eq!(waiting(&host, &mut rx).await, json!([2]));
    while chats.lock()[&INPUT].busy.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }

    chats.submit(&host, submit);
    // The diagnostics read and the chat's calls come in either order.
    let first = rx.recv().await.unwrap();
    let list = json!({ "diagnostics": [] });
    if first["method"] == methods::EDITOR_DIAGNOSTICS {
        answer(&host, &first, &list);
        assert_eq!(waiting(&host, &mut rx).await, json!([]));
        assert_eq!(block(&host, &mut rx, "user").await, "go");
    } else {
        assert_eq!(first["params"]["blocks"], json!([]));
        answer(&host, &first, &Value::Null);
        assert_eq!(turn_start(&host, &mut rx, &json!([])).await, "go");
    }
    block(&host, &mut rx, "notice").await;
    assert_eq!(waiting(&host, &mut rx).await, json!([4]));
    chats.opened(&host, json!({ "tab": TAB, "block": 4 }));
    assert_eq!(waiting(&host, &mut rx).await, json!([]));
    served.join().unwrap();
}

/// A tool's question waits in the chat while its dialog does, then says how
/// it was answered.
#[tokio::test]
async fn a_tool_question_waits_until_answered() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![(
            "agent/prompt",
            Box::new(|request, writer| {
                let ask = json!({ "jsonrpc": "2.0", "id": 90, "method": "agent/confirm",
                    "params": { "id": ID, "backend": "b", "tool": "shell", "summary": "ls",
                        "input": "{}", "timeoutSecs": 60 } });
                writeln!(writer, "{ask}").unwrap();
                let mut line = String::new();
                BufReader::new(writer.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                let said: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(said["result"], json!({ "allow": true }));
                reply(writer, request, &json!({ "text": "ok" }));
            }),
        )],
    );
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    turn_start(&host, &mut rx, &json!([])).await;
    let mut dialog = None;
    let mut calls = Vec::new();
    for _ in 0..3 {
        let call = rx.recv().await.unwrap();
        if call["method"] == methods::UI_CONFIRM {
            dialog = Some(call);
        } else {
            answer(&host, &call, &Value::Null);
            calls.push(call["params"]["blocks"][0].clone());
        }
    }
    assert_eq!(calls[0]["kind"], "permission");
    assert_eq!(calls[0]["text"], "Allow shell?\nls");
    assert_eq!(calls[1], 2);
    answer(&host, &dialog.unwrap(), &json!({ "choice": "allow" }));
    assert_eq!(waiting(&host, &mut rx).await, json!([]));
    let (method, update) = shown(&host, &mut rx).await;
    assert_eq!(method, methods::CHAT_UPDATE);
    assert_eq!(update["text"], "Allow shell?\nls\nallowed once");
    assert_eq!(block(&host, &mut rx, "agent").await, "ok");
    served.join().unwrap();
}

/// Opening a review shows it, and says so when it is over. Opening a tool's
/// line shows the file in the agent's worktree.
#[tokio::test]
async fn opening_a_block_shows_what_it_stands_for() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("wt")).unwrap();
    std::fs::write(dir.path().join("wt/a.rs"), "").unwrap();
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    let feed = chats.lock()[&INPUT].feed.clone();
    let review = feed.wait(ChatBlockKind::Review, "r", Some(Opens::Review(5)));
    shown(&host, &mut rx).await;
    shown(&host, &mut rx).await;
    feed.show(ChatOut::Tool {
        text: "Edit a.rs".to_owned(),
        names: "a.rs".to_owned(),
    });
    assert_eq!(block(&host, &mut rx, "tool").await, "Edit a.rs");

    chats.opened(&host, json!({ "tab": TAB, "block": review }));
    let focus = expect(&mut rx, methods::REVIEW_FOCUS).await;
    assert_eq!(focus["params"], json!({ "review": 5 }));
    let error = json!({ "code": -32602, "message": "no review 5" });
    host.complete(&json!({ "jsonrpc": "2.0", "id": focus["id"], "error": error }));
    let told = expect(&mut rx, methods::UI_NOTIFY).await;
    assert_eq!(told["params"]["message"], REVIEW_OVER);

    chats.opened(&host, json!({ "tab": TAB, "block": review + 1 }));
    let open = expect(&mut rx, methods::EDITOR_OPEN).await;
    let file = dir.path().canonicalize().unwrap().join("wt/a.rs");
    assert_eq!(open["params"], json!({ "path": file, "target": "tab" }));

    // Another tab's block, or one that opens nothing, does nothing.
    chats.opened(&host, json!({ "tab": TAB + 1, "block": review }));
    chats.opened(&host, json!({ "tab": TAB, "block": 99 }));
    assert!(rx.is_empty());
}

/// Closing an idle chat's tab only forgets it: no daemon call.
#[tokio::test]
async fn closing_an_idle_chat_calls_nobody() {
    let dir = tempfile::tempdir().unwrap();
    let (_host, _rx, chats) = open_chat(dir.path()).await;
    chats.closed(json!({ "input": INPUT }));
    assert!(chats.lock().is_empty());
}

/// Only a running agent of this project, in this worktree, can chat.
#[test]
fn is_running_matches_the_id_and_the_worktree() {
    let list = json!({ "agents": [
        { "id": "a-1", "worktree": "/other/a-1" },
        { "id": "b-1", "worktree": "/wt/b-1" },
    ] });
    assert!(is_running(&list, "b-1", Path::new("/wt/b-1")));
    assert!(!is_running(&list, "a-1", Path::new("/wt/a-1")));
    assert!(!is_running(&json!({}), "b-1", Path::new("/wt/b-1")));
}

fn worktree_reply(request: &Value, writer: &mut UnixStream) {
    assert_eq!(request["method"], "worktree/get");
    let worktree = json!({ "id": ID, "path": "/wt/a-1", "branch": "ruvi/agent/a-1",
        "missing": false });
    reply(writer, request, &json!({ "worktree": worktree }));
}

/// A worktree with a running agent in it gives the tab's root.
#[test]
fn locate_finds_a_running_agents_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![
            ("worktree/get", Box::new(worktree_reply)),
            (
                "agent/list",
                Box::new(|request, writer| {
                    assert_eq!(request["method"], "agent/list");
                    let agents = json!({ "agents": [{ "id": ID, "worktree": "/wt/a-1" }] });
                    reply(writer, request, &agents);
                }),
            ),
        ],
    );
    assert_eq!(locate(&target(dir.path())), Ok(PathBuf::from("/wt/a-1")));
    served.join().unwrap();
}

/// A worktree whose agent is not running gets no tab, and says how to start one.
#[test]
fn locate_refuses_an_agent_that_is_not_running() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![
            ("worktree/get", Box::new(worktree_reply)),
            (
                "agent/list",
                Box::new(|request, writer| reply(writer, request, &json!({ "agents": [] }))),
            ),
        ],
    );
    let err = locate(&target(dir.path())).unwrap_err();
    assert_eq!(err, "a-1: not running; start an agent with :Harness start");
    served.join().unwrap();
}

/// An unknown id is the daemon's error, named with the id.
#[test]
fn locate_reports_an_unknown_id() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![(
            "worktree/get",
            Box::new(|request, writer| {
                let error = json!({ "jsonrpc": "2.0", "id": request["id"],
                "error": { "code": -32000, "message": "no agent worktree `a-1`" } });
                writeln!(writer, "{error}").unwrap();
            }),
        )],
    );
    let err = locate(&target(dir.path())).unwrap_err();
    assert_eq!(err, "a-1: no agent worktree `a-1`");
    served.join().unwrap();
}
