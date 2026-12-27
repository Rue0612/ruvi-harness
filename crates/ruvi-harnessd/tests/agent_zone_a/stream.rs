//! Output over a real connection: it streams while the turn runs, and a
//! client that left does not stop the agent.

use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::connection::serve_connection;
use ruvi_harnessd::peer::AGENT_OUTPUT;
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::json;

use super::{CANCEL_DELAY, FLOOD_PROMPT, Fixture, STALL_LIMIT, STREAM_PROMPT, call, start_agent};

/// Serves `count` connections of `sup` on a fresh socket.
fn serve(sup: &Supervisor, count: usize) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("d.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let sup = sup.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(count) {
            serve_connection(&sup, stream.unwrap(), None);
        }
    });
    (dir, path)
}

pub fn output_streams_before_the_response(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let id = start_agent(&sup, fx);
    let (_dir, socket) = serve(&sup, 2);
    let client = DaemonClient::new(socket);
    let params = json!({ "repoPath": fx.repo, "id": id, "prompt": STREAM_PROMPT });

    for turn in 1..=2 {
        let mut seen = Vec::new();
        let result = client
            .call_streaming(
                "agent/prompt",
                &params,
                &mut |method, _| Err((-32601, method.to_owned())),
                &mut |method, note| {
                    assert_eq!(method, AGENT_OUTPUT);
                    seen.push(note.clone());
                },
            )
            .unwrap();
        let chunk =
            |kind: &str, text: &str| json!({ "id": id, "turn": turn, "kind": kind, "text": text });
        assert_eq!(
            seen,
            vec![
                chunk("text", "one "),
                chunk("tool", "Bash: Run: ls"),
                chunk("text", "two"),
                chunk("status", "slow down"),
            ]
        );
        assert_eq!(result["text"], "one two", "the response is unchanged");
    }
    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    println!("test output_streams_before_the_response ... ok");
}

pub fn a_closed_client_does_not_stall_the_agent(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let id = start_agent(&sup, fx);
    let (_dir, socket) = serve(&sup, 1);
    let mut gone = UnixStream::connect(socket).unwrap();
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "agent/prompt",
        "params": { "repoPath": fx.repo, "id": id, "prompt": FLOOD_PROMPT } });
    writeln!(gone, "{request}").unwrap();
    drop(gone);

    // The next turn needs the backend, held by the abandoned turn until it ends.
    let (done, next_turn) = std::sync::mpsc::channel();
    let (next_sup, repo, next_id) = (sup.clone(), fx.repo.clone(), id.clone());
    std::thread::spawn(move || {
        std::thread::sleep(CANCEL_DELAY);
        let params = json!({ "repoPath": repo, "id": next_id, "prompt": STREAM_PROMPT });
        done.send(call(&next_sup, "agent/prompt", &params)).unwrap();
    });
    let turn = next_turn.recv_timeout(STALL_LIMIT).expect("agent stalled");
    assert_eq!(turn.unwrap()["text"], "one two");
    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    println!("test a_closed_client_does_not_stall_the_agent ... ok");
}
