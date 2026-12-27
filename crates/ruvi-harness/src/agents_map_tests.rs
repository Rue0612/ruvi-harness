//! The map against a fake Ruvi (the host channel) and a fake daemon.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use tokio::sync::mpsc;

use super::*;
use crate::other_ruvis::OtherRuvis;

const FLOW: u64 = 4;

fn one(state: &str) -> Value {
    json!([{ "id": "c-1", "repoRoot": "/p", "worktree": "/wt/c-1",
        "state": state, "task": "Do it", "now": null }])
}

/// Answers each `agent/list` in turn, checking the number it has seen, and
/// acknowledges any `team/set_places` calls from `Source::keep`. The last
/// `agent/list` waits for a change that never comes.
fn daemon(dir: &Path, answers: Vec<(Value, Value)>) {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        let mut iter = answers.into_iter().peekable();
        while iter.peek().is_some() {
            let (mut stream, _) = listener.accept_verified().unwrap();
            let mut line = String::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            reader.read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            if request["method"] == "team/set_places" {
                let _ = writeln!(stream, "{}", json!({ "id": request["id"], "result": null }));
                continue;
            }
            let (seen, answer) = iter.next().unwrap();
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
            socket: self.dir.path().join(DEFAULT_SOCKET_NAME).into(),
            others: OtherRuvis::default(),
        };
        tokio::spawn(async move {
            map.open(&host, Chats::default(), place, &KeysConfig::default())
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
    let works = rig.take(methods::UI_FLOW_UPDATE, &done).await;
    assert_eq!(works["nodes"][1]["card"]["status"]["text"], "working");
    assert_eq!(works.get("active"), None, "the user's card stays selected");

    let action = |action: &str, flow: u64| json!({ "flow": flow, "node": agent, "action": action });
    let chosen = rig.map.action(&action(OPEN, FLOW));
    assert!(matches!(chosen, Some(Chosen::Agent(agent)) if agent.id == "c-1"));
    assert_eq!(rig.map.action(&action(NEW, FLOW)), Some(Chosen::New));
    let asked = rig.map.action(&action(MODEL, FLOW));
    assert!(matches!(asked, Some(Chosen::Model(card)) if card.id == "c-1" && !card.in_team));
    assert_eq!(rig.map.action(&action(OPEN, 9)), None, "a review's map");

    // Asking again goes to the open one.
    let again = rig.open();
    let focus = rig.take(methods::UI_FLOW_FOCUS, &done).await;
    assert_eq!(focus["flow"], FLOW);
    again.await.unwrap().unwrap();

    rig.map.closed(&json!({ "flow": 9 }));
    assert!(rig.map.action(&action(NEW, FLOW)).is_some());
    rig.map.closed(&json!({ "flow": FLOW }));
    assert_eq!(rig.map.action(&action(NEW, FLOW)), None);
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
}

#[tokio::test]
async fn without_a_daemon_the_user_reads_why() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, _calls) = mpsc::unbounded_channel();
    let place = Place {
        root: None,
        data_dir: dir.path().to_owned(),
        socket: dir.path().join(DEFAULT_SOCKET_NAME).into(),
        others: OtherRuvis::default(),
    };
    let map = AgentsMap::default();
    let opened = map
        .open(
            &Host::new(tx),
            Chats::default(),
            place,
            &KeysConfig::default(),
        )
        .await;
    assert!(opened.unwrap_err().1.contains("not running"));
}

fn multi_goal_running(goal_count: usize, seen: u64) -> Value {
    let team_count = 12;
    let areas: Vec<Value> = (0..team_count)
        .map(|i| {
            json!({
                "repoRoot": "/p",
                "id": format!("t{i}"),
                "name": format!("Team {i}"),
                "place": i + 1,
                "chosen": false,
            })
        })
        .collect();
    let specs: &[&[usize]] = &[
        &[0, 1, 2],
        &[1, 2, 3],
        &[2, 3, 4],
        &[3, 4, 5],
        &[4, 5, 0],
        &[5, 0, 1],
        &[6, 7, 8],
        &[9, 10, 11],
    ];
    let goals: Vec<Value> = specs
        .iter()
        .take(goal_count)
        .enumerate()
        .map(|(idx, members)| {
            let areas: Vec<Value> = members
                .iter()
                .map(|&m| json!({ "id": format!("t{m}"), "place": idx + 1 }))
                .collect();
            json!({
                "id": format!("g{idx}"),
                "name": format!("Goal {idx}"),
                "repoRoot": "/p",
                "state": "running",
                "done": 0,
                "areas": areas,
                "place": idx + 1,
                "chosen": false,
                "tasks": [],
            })
        })
        .collect();
    json!({ "agents": [], "areas": areas, "goals": goals, "seen": seen })
}

#[test]
fn open_and_show_do_not_stall_current_thread_runtime_timers() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Instant;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        let first = multi_goal_running(7, 1);
        let second = multi_goal_running(8, 2);
        let mut rig = Rig::new(vec![
            (Value::Null, first),
            (json!(1), second),
            (json!(2), Value::Null),
        ]);
        let stop = Arc::new(AtomicBool::new(false));
        let ticks = Arc::new(AtomicUsize::new(0));
        let max_gap_ms = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let ticker = {
            let stop = Arc::clone(&stop);
            let ticks = Arc::clone(&ticks);
            let max_gap_ms = Arc::clone(&max_gap_ms);
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_millis(10));
                interval.tick().await;
                let mut last = Instant::now();
                while !stop.load(Ordering::Relaxed) {
                    interval.tick().await;
                    let gap = u64::try_from(last.elapsed().as_millis()).unwrap_or(u64::MAX);
                    max_gap_ms.fetch_max(gap, Ordering::Relaxed);
                    ticks.fetch_add(1, Ordering::Relaxed);
                    last = Instant::now();
                }
            })
        };

        let opening = rig.open();
        let opened = json!({ "result": { "flow": FLOW } });
        let _ = rig.take(methods::UI_FLOW_OPEN, &opened).await;
        opening.await.unwrap().unwrap();

        let done = json!({ "result": null });
        let _ = rig.take(methods::UI_FLOW_UPDATE, &done).await;

        rig.map.closed(&json!({ "flow": FLOW }));
        stop.store(true, Ordering::Relaxed);
        ticker.await.unwrap();

        assert!(
            ticks.load(Ordering::Relaxed) >= 5,
            "10 ms timer should keep firing during open and show"
        );
        assert!(
            max_gap_ms.load(Ordering::Relaxed) < 100,
            "event loop stalled for {} ms during open/show",
            max_gap_ms.load(Ordering::Relaxed)
        );
    });
}
