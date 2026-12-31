//! Tests for the daemon client answering the daemon's asks.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::thread;

use serde_json::{Value, json};

use super::{ClientError, DaemonClient};

/// Serves one connection: reads the request, sends `asks` one at a time and
/// collects their answers, then answers the request with them.
fn fake_daemon(asks: Vec<Value>) -> (tempfile::TempDir, thread::JoinHandle<Vec<Value>>) {
    fake_daemon_sending(Vec::new(), asks)
}

/// [`fake_daemon`] that first sends `notes`, which expect no answer.
fn fake_daemon_sending(
    notes: Vec<Value>,
    asks: Vec<Value>,
) -> (tempfile::TempDir, thread::JoinHandle<Vec<Value>>) {
    let dir = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(dir.path().join("d.sock")).unwrap();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        for note in notes {
            writeln!(writer, "{note}").unwrap();
        }
        let mut answers = Vec::new();
        for ask in asks {
            writeln!(writer, "{ask}").unwrap();
            line.clear();
            reader.read_line(&mut line).unwrap();
            answers.push(serde_json::from_str(&line).unwrap());
        }
        let done = json!({ "jsonrpc": "2.0", "id": request["id"], "result": { "done": true } });
        writeln!(writer, "{done}").unwrap();
        answers
    });
    (dir, handle)
}

#[test]
fn asks_are_answered_before_the_result() {
    let ask = json!({ "jsonrpc": "2.0", "id": "daemon-ask-1", "method": "agent/confirm", "params": { "tool": "Bash" } });
    let (dir, daemon) = fake_daemon(vec![ask]);
    let client = DaemonClient::new(dir.path().join("d.sock"));
    let mut seen = Vec::new();
    let result = client
        .call_answering("agent/prompt", &json!({}), &mut |method, params| {
            seen.push((method.to_owned(), params.clone()));
            Ok(json!({ "allow": true }))
        })
        .unwrap();
    assert_eq!(result, json!({ "done": true }));
    assert_eq!(
        seen,
        vec![("agent/confirm".to_owned(), json!({ "tool": "Bash" }))]
    );
    let answers = daemon.join().unwrap();
    assert_eq!(answers[0]["id"], "daemon-ask-1");
    assert_eq!(answers[0]["result"], json!({ "allow": true }));
}

#[test]
fn plain_calls_refuse_asks() {
    let ask = json!({ "jsonrpc": "2.0", "id": "daemon-ask-1", "method": "agent/confirm" });
    let (dir, daemon) = fake_daemon(vec![ask]);
    let client = DaemonClient::new(dir.path().join("d.sock"));
    let result = client.call("agent/prompt", &json!({})).unwrap();
    assert_eq!(result, json!({ "done": true }));
    let answers = daemon.join().unwrap();
    assert_eq!(answers[0]["error"]["code"], -32601);
}

#[test]
fn notifications_arrive_in_order_and_are_never_answered() {
    let note = |text: &str| json!({ "jsonrpc": "2.0", "method": "agent/output", "params": { "text": text } });
    let ask = json!({ "jsonrpc": "2.0", "id": "daemon-ask-1", "method": "agent/confirm" });
    let (dir, daemon) = fake_daemon_sending(vec![note("a"), note("b")], vec![ask]);
    let client = DaemonClient::new(dir.path().join("d.sock"));
    let mut seen = Vec::new();
    let result = client
        .call_streaming(
            "agent/prompt",
            &json!({}),
            &mut |_, _| Ok(json!({ "allow": false })),
            &mut |method, params| seen.push(format!("{method} {}", params["text"])),
        )
        .unwrap();
    assert_eq!(result, json!({ "done": true }));
    assert_eq!(seen, ["agent/output \"a\"", "agent/output \"b\""]);
    // The first line back answers the ask: nothing was sent for the notes.
    assert_eq!(daemon.join().unwrap()[0]["id"], "daemon-ask-1");
}

#[test]
fn plain_calls_skip_notifications() {
    let note = json!({ "jsonrpc": "2.0", "method": "agent/output", "params": {} });
    let (dir, daemon) = fake_daemon_sending(vec![note], Vec::new());
    let client = DaemonClient::new(dir.path().join("d.sock"));
    assert_eq!(
        client.call("agent/prompt", &json!({})).unwrap(),
        json!({ "done": true })
    );
    assert_eq!(daemon.join().unwrap(), [] as [Value; 0]);
}

#[test]
fn a_missing_daemon_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let client = DaemonClient::new(dir.path().join("none.sock"));
    assert!(matches!(
        client.call("daemon/ping", &json!({})),
        Err(ClientError::NotRunning(_))
    ));
}

/// Regression: a daemon killed during a turn was a "malformed response".
#[test]
fn a_daemon_that_ends_before_its_answer_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(dir.path().join("d.sock")).unwrap();
    let daemon = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
    });
    let client = DaemonClient::new(dir.path().join("d.sock"));
    let err = client.call("agent/prompt", &json!({})).unwrap_err();
    assert!(matches!(err, ClientError::Stopped), "{err}");
    daemon.join().unwrap();
}
