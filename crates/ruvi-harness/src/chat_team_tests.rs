//! A Plan turn whose card is answered, against a fake Ruvi and a fake daemon.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::mpsc;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use serde_json::{Value, json};

use super::super::{Start, Target, open, tests::start};
use super::*;
use crate::test_daemon::Ruvi;
use ruvi_plugin_sdk::protocol::methods as home_methods;

const INPUT: u64 = 3;
const TIMEOUT_SECS: u64 = 60;

/// Serves turns in `dir`: the first asks about a team and sends the answer
/// it got. Each turn sends its mode and prompt.
fn daemon(dir: &std::path::Path) -> mpsc::Receiver<Value> {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || {
        let mut asked = false;
        while let Ok((mut stream, _)) = listener.accept_verified() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut read = || {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                serde_json::from_str::<Value>(&line).unwrap()
            };
            let request = read();
            assert_eq!(request["method"], "agent/prompt");
            let sent = &request["params"];
            let _ = tell.send(json!([sent["mode"], sent["prompt"]]));
            if !std::mem::replace(&mut asked, true) {
                let ask = json!({
                    "jsonrpc": "2.0",
                    "id": 91,
                    "method": "agent/team",
                    "params": {
                        "id": "a-1", "goal": "g", "tasks": 1, "atOnce": 1,
                        "speedupPercent": 100, "timeoutSecs": TIMEOUT_SECS,
                    },
                });
                writeln!(stream, "{ask}").unwrap();
                let _ = tell.send(read()["result"].clone());
            }
            let done = json!({ "jsonrpc": "2.0", "id": request["id"], "result": { "text": "" } });
            writeln!(stream, "{done}").unwrap();
        }
    });
    told
}

/// Sends a message in Plan and picks `choice` on the card. Returns what the
/// daemon was told, up to `count` things, and the modes the box showed.
async fn team_turn(choice: Value, count: usize) -> (Vec<Value>, Vec<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let told = daemon(dir.path());
    let mut ruvi = Ruvi::new();
    let chats = Chats::default();
    let target = Target {
        id: "a-1".to_owned(),
        project_root: PathBuf::from("/p"),
        socket: dir.path().join(DEFAULT_SOCKET_NAME).into(),
    };
    let start = Start {
        mode: Mode::Plan,
        ..start()
    };
    let (host, opening) = (ruvi.host.clone(), chats.clone());
    let opened = tokio::spawn(async move {
        let input = open(&host, &opening, target, PathBuf::from("/w"), start).await;
        opening.send(&host, input.unwrap(), "Do it", &[]);
    });
    let (mut got, mut modes) = (Vec::new(), Vec::new());
    while got.len() < count {
        while let Ok(thing) = told.try_recv() {
            got.push(thing);
        }
        let answer = json!({ "tab": 1, "input": INPUT, "choice": choice, "diagnostics": [] });
        let next = tokio::time::timeout(std::time::Duration::from_millis(20), ruvi.next(&answer));
        if let Ok((method, params)) = next.await
            && method == home_methods::UI_INPUT_STATUS
        {
            modes.push(params["status"][0]["text"].clone());
        }
    }
    opened.await.unwrap();
    (got, modes)
}

#[tokio::test]
async fn one_agent_goes_on_in_build() {
    let (told, modes) = team_turn(json!("one_agent"), 3).await;
    assert_eq!(told[0][0], "plan", "the planner only reads");
    assert_eq!(
        told[1],
        json!({ "choice": "one_agent", "said": "chosen: One agent, start now" })
    );
    assert_eq!(told[2], json!(["build", DO_IT_ALONE]));
    assert_eq!(modes, ["Plan", "Build"]);
}

#[tokio::test]
async fn another_answer_starts_nothing() {
    for (picked, answer) in [(json!("team"), json!("team")), (Value::Null, Value::Null)] {
        let (told, modes) = team_turn(picked, 2).await;
        assert_eq!(told[1]["choice"], answer);
        assert_eq!(modes, ["Plan"]);
    }
}
