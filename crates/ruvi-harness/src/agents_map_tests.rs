//! The map against a fake Ruvi (the host channel) and a fake daemon.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use tokio::sync::mpsc;

use super::*;

const FLOW: u64 = 4;

fn one(state: &str) -> Value {
    json!([{ "id": "c-1", "repoRoot": "/p", "worktree": "/wt/c-1",
        "state": state, "task": "Do it", "now": null }])
}

/// Answers each `agent/list` in turn, checking the number it has seen. The
/// last one waits for a change that never comes.
fn daemon(dir: &Path, answers: Vec<(Value, Value)>) {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for (seen, answer) in answers {
            let (mut stream, _) = listener.accept_verified().unwrap();
            let mut line = String::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            reader.read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["method"], "agent/list");
            assert_eq!(request["params"]["seen"], seen);
            if answer.is_null() {
                held.push(stream);
                continue;
            }
            writeln!(
                stream,
                "{}",
                json!({ "id": request["id"], "result": answer })
            )
            .unwrap();
        }
        std::thread::park();
    });
}

struct Rig {
    map: AgentsMap,
    host: Host,
    calls: mpsc::UnboundedReceiver<Value>,
    dir: tempfile::TempDir,
}

impl Rig {
    fn new(answers: Vec<(Value, Value)>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        daemon(dir.path(), answers);
        let (tx, calls) = mpsc::unbounded_channel();
        Self {
            map: AgentsMap::default(),
            host: Host::new(tx),
            calls,
            dir,
        }
    }

    fn open(&self) -> tokio::task::JoinHandle<Result<(), (Level, String)>> {
        let (map, host) = (self.map.clone(), self.host.clone());
        let place = Place {
            root: Some("/p".into()),
            data_dir: self.dir.path().to_owned(),
            socket: self.dir.path().join(DEFAULT_SOCKET_NAME),
        };
        tokio::spawn(async move {
            map.open(&host, Chats::default(), place, KeysConfig::default())
                .await
        })
    }

    /// The parameters of the next call, a `method`, answered with `answer`.
    async fn take(&mut self, method: &str, answer: &Value) -> Value {
        let call = self.calls.recv().await.unwrap();
        assert_eq!(call["method"], method, "{call}");
        let mut answer = answer.clone();
        answer["id"] = call["id"].clone();
        self.host.complete(&answer);
        call["params"].clone()
    }
}

#[tokio::test]
async fn the_map_follows_the_daemon_until_it_closes() {
    let mut rig = Rig::new(vec![
        (Value::Null, json!({ "agents": one("idle"), "seen": 1 })),
        (json!(1), json!({ "agents": one("working"), "seen": 2 })),
        (json!(2), Value::Null),
    ]);
    let opening = rig.open();
    let opened = json!({ "result": { "flow": FLOW } });
    let map = rig.take(methods::UI_FLOW_OPEN, &opened).await;
    assert_eq!(
        (&map["layout"], &map["mode"]),
        (&json!("around"), &json!("map"))
    );
    let edge = &map["edges"][0];
    let (project, agent) = (&map["nodes"][0]["id"], &map["nodes"][1]["id"]);
    assert_eq!((&edge["from"], &edge["to"]), (project, agent));
    assert_eq!(edge["style"], MUTED, "which an older Ruvi refuses");
    opening.await.unwrap().unwrap();

    let done = json!({ "result": null });
    let same = rig.take(methods::UI_FLOW_UPDATE, &done).await;
    assert_eq!(same["nodes"], map["nodes"]);
    let works = rig.take(methods::UI_FLOW_UPDATE, &done).await;
    assert_eq!(works["nodes"][1]["card"]["status"]["text"], "working");
    assert_eq!(works.get("active"), None, "the user's card stays selected");

    let action = |action: &str, flow: u64, node: &Value| json!({ "flow": flow, "node": node, "action": action });
    let chosen = rig.map.action(&action(OPEN, FLOW, agent));
    assert!(matches!(chosen, Some(Chosen::Agent(agent)) if agent.id == "c-1"));
    assert_eq!(
        rig.map.action(&action(NEW, FLOW, agent)),
        Some(Chosen::New(Some(PathBuf::from("/p"))))
    );
    assert_eq!(
        rig.map.action(&action(NEW, FLOW, project)),
        Some(Chosen::New(Some(PathBuf::from("/p"))))
    );
    assert!(matches!(
        rig.map.action(&action(CANCEL, FLOW, agent)),
        Some(Chosen::Cancel(agent)) if agent.id == "c-1"
    ));
    assert!(matches!(
        rig.map.action(&action(STOP, FLOW, agent)),
        Some(Chosen::Stop(agent)) if agent.id == "c-1"
    ));
    assert_eq!(
        rig.map.action(&action(OPEN, 9, agent)),
        None,
        "a review's map"
    );

    // Asking again goes to the open one.
    let again = rig.open();
    let focus = rig.take(methods::UI_FLOW_FOCUS, &done).await;
    assert_eq!(focus["flow"], FLOW);
    again.await.unwrap().unwrap();

    rig.map.closed(&json!({ "flow": 9 }));
    assert!(rig.map.action(&action(NEW, FLOW, agent)).is_some());
    rig.map.closed(&json!({ "flow": FLOW }));
    assert_eq!(rig.map.action(&action(NEW, FLOW, agent)), None);
}

#[tokio::test]
async fn an_older_daemon_or_ruvi_is_named() {
    let old = json!({ "agents": [{ "id": "c-1", "repoRoot": "/p", "worktree": "/w" }] });
    let rig = Rig::new(vec![(Value::Null, old)]);
    let err = rig.open().await.unwrap().unwrap_err();
    assert_eq!(err, (Level::Warn, OLD_DAEMON.to_owned()));

    let now = json!({ "agents": one("idle"), "seen": 1 });
    let mut rig = Rig::new(vec![(Value::Null, now)]);
    let opening = rig.open();
    let refused =
        json!({ "error": { "code": INVALID_PARAMS, "message": "unknown variant `muted`" } });
    let _ = rig.take(methods::UI_FLOW_OPEN, &refused).await;
    let err = opening.await.unwrap().unwrap_err();
    assert_eq!(err, (Level::Error, OLD_RUVI.to_owned()));
    assert!(!OLD_RUVI.contains("decision"));
}

#[tokio::test]
async fn without_a_daemon_the_user_reads_why() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _calls) = mpsc::unbounded_channel();
    let place = Place {
        root: None,
        data_dir: dir.path().to_owned(),
        socket: dir.path().join(DEFAULT_SOCKET_NAME),
    };
    let map = AgentsMap::default();
    let opened = map
        .open(
            &Host::new(tx),
            Chats::default(),
            place,
            KeysConfig::default(),
        )
        .await;
    assert!(opened.unwrap_err().1.contains("not running"));
}
