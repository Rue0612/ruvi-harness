//! Tests for the daemon's asks back to the client.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{ConnectionLimiter, SocketPeer};
use crate::peer::{AGENT_CONFIRM, AGENT_OUTPUT, PeerAsk};

/// Long enough for a client thread to answer on a loaded CI machine.
const ANSWER_WAIT: Duration = Duration::from_secs(10);
/// Short enough to keep the timeout test quick.
const SHORT_WAIT: Duration = Duration::from_millis(200);
/// Enough unread notifications to fill any socket buffer.
const STALL_BYTES: usize = 256 * 1024;
const STALL_NOTES: usize = 64;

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

#[test]
fn a_client_that_stops_reading_is_dropped() {
    let (daemon, far) = UnixStream::pair().unwrap();
    let mut writer = daemon.try_clone().unwrap();
    let mut reader = BufReader::new(daemon.try_clone().unwrap());
    let mut next = 0;
    let mut peer = SocketPeer::new(&mut reader, &mut writer, &mut next);
    daemon.set_write_timeout(Some(SHORT_WAIT)).unwrap();
    let big = json!({ "text": "x".repeat(STALL_BYTES) });

    let started = Instant::now();
    for _ in 0..STALL_NOTES {
        peer.notify(AGENT_OUTPUT, &big);
    }
    assert!(started.elapsed() < ANSWER_WAIT, "only one write may block");
    assert_eq!(peer.ask(AGENT_CONFIRM, &json!({}), ANSWER_WAIT), None);
    drop(far);
}

#[test]
fn a_notification_has_no_id() {
    let (daemon, far) = UnixStream::pair().unwrap();
    let mut writer = daemon.try_clone().unwrap();
    let mut reader = BufReader::new(daemon);
    let mut next = 0;
    SocketPeer::new(&mut reader, &mut writer, &mut next).notify(AGENT_OUTPUT, &json!({ "a": 1 }));
    let note = read_ask(&mut BufReader::new(far));
    assert_eq!(
        note,
        json!({ "jsonrpc": "2.0", "method": AGENT_OUTPUT, "params": { "a": 1 } })
    );
}

#[test]
fn connection_limiter_tracks_active_and_waiting_until_drop() {
    let limiter = ConnectionLimiter::new(2);
    assert_eq!(limiter.active(), 0);
    assert_eq!(limiter.waiting(), 0);

    let first = limiter.try_acquire().expect("first connection");
    let second = limiter.try_acquire().expect("second connection");
    assert_eq!(limiter.active(), 2);
    assert_eq!(limiter.waiting(), 2);
    assert!(limiter.try_acquire().is_none());

    drop(first);
    assert_eq!(limiter.active(), 1);
    assert_eq!(limiter.waiting(), 1);

    drop(second);
    assert_eq!(limiter.active(), 0);
    assert_eq!(limiter.waiting(), 0);
}

#[test]
fn connection_limiter_only_listens_releases_waiting_without_releasing_slot() {
    let limiter = ConnectionLimiter::new(1);
    let mut guard = limiter.try_acquire().expect("connection slot");
    assert_eq!(limiter.active(), 1);
    assert_eq!(limiter.waiting(), 1);

    guard.only_listens();
    assert_eq!(limiter.active(), 1);
    assert_eq!(limiter.waiting(), 0);
    assert!(limiter.try_acquire().is_none());

    // Calling only_listens again is idempotent and must not underflow waiting.
    guard.only_listens();
    assert_eq!(limiter.active(), 1);
    assert_eq!(limiter.waiting(), 0);

    drop(guard);
    assert_eq!(limiter.active(), 0);
    assert_eq!(limiter.waiting(), 0);
    assert!(limiter.try_acquire().is_some());
}

#[test]
fn connection_limiter_zero_cap_rejects() {
    let limiter = ConnectionLimiter::new(0);
    assert!(limiter.try_acquire().is_none());
    assert_eq!(limiter.active(), 0);
    assert_eq!(limiter.waiting(), 0);
}
