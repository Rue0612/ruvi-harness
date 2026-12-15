//! Tests for the daemon's asks back to the client.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::SocketPeer;
use crate::peer::{AGENT_CONFIRM, PeerAsk};

/// Long enough for a client thread to answer on a loaded CI machine.
const ANSWER_WAIT: Duration = Duration::from_secs(10);
/// Short enough to keep the timeout test quick.
const SHORT_WAIT: Duration = Duration::from_millis(200);

/// Runs `client` on the far end of a socket pair and asks it one question.
fn ask_with(
    client: impl FnOnce(BufReader<UnixStream>, UnixStream) + Send + 'static,
    timeout: Duration,
) -> Option<Value> {
    let (daemon, far) = UnixStream::pair().unwrap();
    let far_writer = far.try_clone().unwrap();
    let handle = thread::spawn(move || client(BufReader::new(far), far_writer));
    let mut writer = daemon.try_clone().unwrap();
    let mut reader = BufReader::new(daemon);
    let mut next = 0;
    let answer = SocketPeer::new(&mut reader, &mut writer, &mut next).ask(
        AGENT_CONFIRM,
        &json!({}),
        timeout,
    );
    drop(writer);
    drop(reader);
    handle.join().unwrap();
    answer
}

fn read_ask(reader: &mut BufReader<UnixStream>) -> Value {
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

#[test]
fn the_matching_answer_comes_back() {
    let answer = ask_with(
        |mut reader, mut writer| {
            let ask = read_ask(&mut reader);
            assert_eq!(ask["method"], AGENT_CONFIRM);
            let reply = json!({ "jsonrpc": "2.0", "id": ask["id"], "result": { "allow": true } });
            writeln!(writer, "{reply}").unwrap();
        },
        ANSWER_WAIT,
    );
    assert_eq!(answer, Some(json!({ "allow": true })));
}

#[test]
fn other_lines_are_skipped() {
    let answer = ask_with(
        |mut reader, mut writer| {
            let ask = read_ask(&mut reader);
            writeln!(writer, "not json").unwrap();
            writeln!(
                writer,
                "{}",
                json!({ "id": "old", "result": { "allow": true } })
            )
            .unwrap();
            writeln!(writer, "{}", json!({ "id": ask["id"], "method": "x" })).unwrap();
            writeln!(
                writer,
                "{}",
                json!({ "id": ask["id"], "result": { "allow": false } })
            )
            .unwrap();
        },
        ANSWER_WAIT,
    );
    assert_eq!(answer, Some(json!({ "allow": false })));
}

#[test]
fn an_error_answer_is_none() {
    let answer = ask_with(
        |mut reader, mut writer| {
            let ask = read_ask(&mut reader);
            let reply = json!({ "id": ask["id"], "error": { "code": -1, "message": "no" } });
            writeln!(writer, "{reply}").unwrap();
        },
        ANSWER_WAIT,
    );
    assert_eq!(answer, None);
}

#[test]
fn silence_times_out_and_a_hang_up_is_none() {
    let silent = ask_with(
        |mut reader, _writer| {
            let _ = read_ask(&mut reader);
            // Stays quiet until the daemon side closes.
            let mut rest = String::new();
            let _ = reader.read_line(&mut rest);
        },
        SHORT_WAIT,
    );
    assert_eq!(silent, None);

    let hung_up = ask_with(|reader, writer| drop((reader, writer)), ANSWER_WAIT);
    assert_eq!(hung_up, None);
}
