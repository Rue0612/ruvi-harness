//! The chat tab against a fake Ruvi (the host channel) and a fake daemon
//! (a real `daemon.sock` served by a test thread).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};

use super::*;

const ID: &str = "a-1";
const TAB: u64 = 1;
const BUFFER: u64 = 7;
const INPUT: u64 = 3;
const STREAM: u64 = 9;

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

/// Expects the next transcript write, answers it, and returns its text.
async fn written(host: &Host, rx: &mut mpsc::UnboundedReceiver<Value>) -> String {
    let write = expect(rx, methods::EDITOR_STREAM_WRITE).await;
    assert_eq!(write["params"]["stream"], STREAM);
    answer(host, &write, &Value::Null);
    write["params"]["text"].as_str().unwrap().to_owned()
}

/// Answers the turn's `editor/diagnostics` read with `list` and returns the
/// echo of the user's line, written meanwhile: the two go out from separate
/// tasks, so in either order.
async fn turn_start(host: &Host, rx: &mut mpsc::UnboundedReceiver<Value>, list: &Value) -> String {
    let mut echo = None;
    for _ in 0..2 {
        let message = rx.recv().await.unwrap();
        if message["method"] == methods::EDITOR_DIAGNOSTICS {
            assert_eq!(message["params"], json!({}));
            answer(host, &message, &json!({ "diagnostics": list }));
        } else {
            assert_eq!(message["method"], methods::EDITOR_STREAM_WRITE, "{message}");
            answer(host, &message, &Value::Null);
            echo = message["params"]["text"].as_str().map(str::to_owned);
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
        async move { open(&host, &chats, target, PathBuf::from("/wt/a-1")).await }
    });
    let tab = expect(&mut rx, methods::TAB_OPEN).await;
    answer(&host, &tab, &json!({ "tab": TAB, "buffer": BUFFER }));
    let input = expect(&mut rx, methods::UI_INPUT_OPEN).await;
    answer(&host, &input, &json!({ "input": INPUT }));
    let stream = expect(&mut rx, methods::EDITOR_STREAM_OPEN).await;
    answer(&host, &stream, &json!({ "stream": STREAM }));
    assert_eq!(
        opening.await.unwrap().unwrap(),
        "a-1: chat opened in a new tab"
    );
    (host, rx, chats)
}

/// The chat opens a transcript tab on the worktree, docks the input box in
/// that tab and streams into that tab's transcript from its top: never a
/// split or panel, never another buffer (decision 0005, Ruvi ADR 0022).
#[tokio::test]
async fn open_asks_for_a_transcript_tab_input_and_stream() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (host, chats) = (Host::new(tx), Chats::default());
    let dir = tempfile::tempdir().unwrap();
    let opening = tokio::spawn({
        let (host, chats, target) = (host.clone(), chats.clone(), target(dir.path()));
        async move { open(&host, &chats, target, PathBuf::from("/wt/a-1")).await }
    });
    let tab = expect(&mut rx, methods::TAB_OPEN).await;
    assert_eq!(
        tab["params"],
        json!({ "root": "/wt/a-1", "title": "Chat a-1", "transcript": true })
    );
    answer(&host, &tab, &json!({ "tab": TAB, "buffer": BUFFER }));
    let input = expect(&mut rx, methods::UI_INPUT_OPEN).await;
    assert_eq!(input["params"]["tab"], TAB);
    assert_eq!(input["params"]["prompt"], INPUT_PROMPT);
    answer(&host, &input, &json!({ "input": INPUT }));
    let stream = expect(&mut rx, methods::EDITOR_STREAM_OPEN).await;
    assert_eq!(
        stream["params"],
        json!({ "buffer": BUFFER, "at": { "line": 0, "col": 0 } })
    );
    answer(&host, &stream, &json!({ "stream": STREAM }));
    opening.await.unwrap().unwrap();
    assert!(chats.lock().contains_key(&INPUT));
}

/// A Ruvi without transcript tabs answers no buffer: the chat fails instead
/// of writing anywhere else.
#[tokio::test]
async fn open_fails_without_a_transcript_buffer() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (host, chats) = (Host::new(tx), Chats::default());
    let dir = tempfile::tempdir().unwrap();
    let opening = tokio::spawn({
        let (host, chats, target) = (host.clone(), chats.clone(), target(dir.path()));
        async move { open(&host, &chats, target, PathBuf::from("/wt")).await }
    });
    let tab = expect(&mut rx, methods::TAB_OPEN).await;
    answer(&host, &tab, &json!({ "tab": TAB }));
    let err = opening.await.unwrap().unwrap_err();
    assert!(err.message.contains("ADR 0022"), "{}", err.message);
    assert!(chats.lock().is_empty());
}

/// A submitted line is echoed, sent as one `agent/prompt` with tool asks on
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
    assert_eq!(turn_start(&host, &mut rx, &list).await, "\n> hi there\n\n");
    assert_eq!(written(&host, &mut rx).await, "Hel");
    assert_eq!(written(&host, &mut rx).await, "lo");
    assert_eq!(written(&host, &mut rx).await, "\n[turn ended] end_turn\n");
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
/// refused in the transcript. Closing the tab mid-turn cancels the turn, so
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
    assert_eq!(
        turn_start(&host, &mut rx, &json!([])).await,
        "\n> first\n\n"
    );
    chats.submit(&host, json!({ "input": INPUT, "text": "second" }));
    let busy = written(&host, &mut rx).await;
    assert!(busy.starts_with("\n[busy] "), "{busy}");
    chats.closed(json!({ "input": INPUT }));
    assert!(chats.lock().is_empty());
    served.join().unwrap();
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
