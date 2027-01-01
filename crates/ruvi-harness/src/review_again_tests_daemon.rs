//! The daemon of the tests, which answers each `review/proofs` when the test
//! says so.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::{CLASHES, CONFLICT, JOINED, MOVED, UNJOINABLE};

/// A `review/proofs` the daemon got, and how to answer it.
pub(super) struct Asked {
    pub head: String,
    pub run: String,
    pub answer: std::sync::mpsc::Sender<Value>,
}

/// One call the fake daemon got.
pub(super) enum Call {
    Proofs(Asked),
    /// `review/words`.
    Words(Asked),
    /// `review/secrets`, with its params, and how to answer it.
    Secrets(Value, std::sync::mpsc::Sender<Value>),
    /// `review/proofs_stop`, with its params.
    Stop(Value),
    /// `chat/reviewed`, and what it says of a pull request.
    Saved(Value),
    /// `agent/accepted`.
    Accepted,
}

pub(super) fn daemon(dir: &Path) -> UnboundedReceiver<Call> {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    let (tx, rx) = unbounded_channel();
    std::thread::spawn(move || {
        while let Ok(stream) = listener.accept() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut writer = stream.try_clone().unwrap();
                let mut line = String::new();
                BufReader::new(stream).read_line(&mut line).unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let params = &request["params"];
                let text = |key: &str| params[key].as_str().unwrap_or_default().to_owned();
                let (head, run) = (text("head"), text("run"));
                if request["method"] == "review/join" {
                    if request["params"]["files"][0]["current"] == UNJOINABLE {
                        // Dies before it answers.
                        return;
                    }
                    if request["params"]["files"][0]["current"] == CONFLICT {
                        let clash = json!({
                            "path": "a.rs", "outcome": "held", "detail": "conflict in a.rs",
                        });
                        let result = json!({ "results": [clash] });
                        let id = &request["id"];
                        let reply = json!({ "jsonrpc": "2.0", "id": id, "result": result });
                        let _ = writeln!(writer, "{reply}");
                        return;
                    }
                    if request["params"]["files"][0]["current"] == CLASHES {
                        let clash = json!({
                            "path": "a.rs", "outcome": "held", "detail": "same lines",
                        });
                        let result = json!({ "results": [clash] });
                        let id = &request["id"];
                        let reply = json!({ "jsonrpc": "2.0", "id": id, "result": result });
                        let _ = writeln!(writer, "{reply}");
                        return;
                    }
                    // Both changed the file: `MOVED` with the agent's line.
                    assert_eq!(request["params"]["files"][0]["current"], MOVED);
                    let joined = json!({
                        "path": "a.rs", "outcome": "joined", "text": JOINED,
                        "bothSides": [{ "qualname": "b", "kind": "fn" }],
                    });
                    let result = json!({ "results": [joined] });
                    let reply = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
                    let _ = writeln!(writer, "{reply}");
                    return;
                }
                let result = if request["method"] == "review/proofs" {
                    let (answer, wait) = std::sync::mpsc::channel();
                    let _ = tx.send(Call::Proofs(Asked { head, run, answer }));
                    wait.recv().unwrap_or_default()
                } else if request["method"] == "review/words" {
                    let (answer, wait) = std::sync::mpsc::channel();
                    let _ = tx.send(Call::Words(Asked { head, run, answer }));
                    wait.recv().unwrap_or_default()
                } else if request["method"] == "review/secrets" {
                    let (answer, wait) = std::sync::mpsc::channel();
                    let _ = tx.send(Call::Secrets(params.clone(), answer));
                    wait.recv().unwrap_or_default()
                } else if request["method"] == "review/proofs_stop" {
                    let _ = tx.send(Call::Stop(params.clone()));
                    json!({ "stopped": true })
                } else if request["method"] == "agent/accepted" {
                    let _ = tx.send(Call::Accepted);
                    json!({})
                } else {
                    let _ = tx.send(Call::Saved(params["pullRequest"].clone()));
                    json!({})
                };
                let reply = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
                let _ = writeln!(writer, "{reply}");
            });
        }
    });
    rx
}
