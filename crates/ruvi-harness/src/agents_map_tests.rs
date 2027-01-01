//! The map against a fake Ruvi (the host channel) and a fake daemon.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use tokio::sync::mpsc;

use super::*;
use crate::agents_map_cards::MAX_TEXT;
use crate::other_ruvis::OtherRuvis;

const FLOW: u64 = 4;

fn one(state: &str) -> Value {
    json!([{ "id": "c-1", "repoRoot": "/p", "worktree": "/wt/c-1",
        "state": state, "task": "Do it", "now": null }])
}

/// Answers each `agent/list` in turn, checking the number it has seen. The last
/// `agent/list` waits for a change that never comes.
fn daemon(dir: &Path, answers: Vec<(Value, Value)>) {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        let mut iter = answers.into_iter();
        loop {
            let mut stream = listener.accept().unwrap();
            let mut line = String::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            reader.read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            if request["method"] == "roadmap/read" {
                let tasks = json!([{ "task": { "id": "1", "name": "Fix it" }, "status": "free" }]);
                let answer = json!({ "id": request["id"], "result": { "tasks": tasks } });
                let _ = writeln!(stream, "{answer}");
                continue;
            }
            if request["method"] == "roadmap/decisions" {
                let one = json!({ "number": "0001", "title": "One", "path": "docs/decisions/0001-one.md" });
                let answer = json!({ "decisions": [one], "more": 0 });
                let _ = writeln!(
                    stream,
                    "{}",
                    json!({ "id": request["id"], "result": answer })
                );
                continue;
            }
            let Some((seen, answer)) = iter.next() else {
                held.push(stream);
                continue;
            };
            assert_eq!(request["method"], "agent/list");
            assert_eq!(request["params"]["seen"], seen);
            if answer.is_null() {
                held.push(stream);
                continue;
            }
            let mut told = json!({ "id": request["id"] });
            if let Some(message) = answer.get("error") {
                told["error"] = json!({ "code": -1, "message": message });
            } else {
                told["result"] = answer;
            }
            writeln!(stream, "{told}").unwrap();
        }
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
    let columns = map["columns"].as_array().unwrap().iter();
    let columns: Vec<_> = columns.map(|column| &column["label"]).collect();
    let all = ["Waits", "Can start", "Working", "Needs you", "Done"];
    assert_eq!(columns, all, "of its board");
    assert_eq!(
        map["stages"],
        json!([{ "label": "Now" }, { "label": "After" }])
    );
    let nodes = map["nodes"].as_array().unwrap();
    let task = nodes.iter().find(|node| node["title"] == "Fix it").unwrap();
    assert_eq!(task["group"], "Can start");
    assert_eq!(nodes[0]["card"]["border"], OPEN_FOLDER);
    let agent = &nodes[1]["id"];
    opening.await.unwrap().unwrap();

    let done = json!({ "result": null });
    let works = rig.take(methods::UI_FLOW_UPDATE, &done).await;
    let mut changed = works["upsertNodes"].as_array().unwrap().iter();
    let card = changed.find(|node| node["id"] == *agent).unwrap();
    assert_eq!(card["card"]["status"]["text"], "working");
    assert_eq!(works.get("active"), None, "the user's card stays selected");

    let action = |action: &str, flow: u64| json!({ "flow": flow, "node": agent, "action": action });
    let chosen = rig.map.action(&action(OPEN, FLOW));
    assert!(matches!(chosen, Some(Chosen::Agent(agent)) if agent.id == "c-1"));
    assert_eq!(rig.map.action(&action(NEW, FLOW)), Some(Chosen::New));
    let asked = rig.map.action(&action(MODEL, FLOW));
    assert!(matches!(asked, Some(Chosen::Model(card)) if card.id == "c-1" && !card.in_team));
    assert_eq!(rig.map.action(&action(OPEN, 9)), None, "a review's map");
    assert_eq!(rig.map.action(&action(IMPORT, FLOW)), Some(Chosen::Import));
    let read = json!({ "flow": FLOW, "node": task["id"], "action": READ_TASK });
    let text = Chosen::Read("Fix it".to_owned());
    assert_eq!(rig.map.action(&read), Some(text));

    let one = nodes.iter().find(|node| node["title"] == "One").unwrap();
    let open = json!({ "flow": FLOW, "node": one["id"], "action": OPEN });
    let file = Chosen::File("/p/docs/decisions/0001-one.md".into());
    assert_eq!(rig.map.action(&open), Some(file));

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
    assert_eq!(err, (Level::Warn, source::OLD_DAEMON.to_owned()));

    let now = json!({ "agents": one("idle"), "seen": 1 });
    let mut rig = Rig::new(vec![(Value::Null, now)]);
    let opening = rig.open();
    let refused =
        json!({ "error": { "code": INVALID_PARAMS, "message": "unknown variant `open-folder`" } });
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

/// How long this thread has run on a processor. A busy machine makes it wait,
/// and that doesn't count.
#[cfg(target_os = "linux")]
fn own_time() -> Duration {
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    let ran = stat.split(' ').next().unwrap();
    Duration::from_nanos(ran.parse().unwrap())
}

/// The most that the thread which serves everything did between two ticks of a
/// timer, while `work` ran. Finding the places of the cards is for another one.
#[cfg(target_os = "linux")]
pub async fn busiest(work: impl Future<Output = ()>) -> Duration {
    const TICK: Duration = Duration::from_millis(10);

    let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
    let ticker = tokio::spawn(async move {
        let mut interval = tokio::time::interval(TICK);
        let (mut most, mut last) = (Duration::ZERO, own_time());
        while stopped.try_recv().is_err() {
            interval.tick().await;
            let now = own_time();
            most = most.max(now.saturating_sub(last));
            last = now;
        }
        most
    });
    work.await;
    stop.send(()).unwrap();
    ticker.await.unwrap()
}

/// What nobody notices.
#[cfg(target_os = "linux")]
pub const SHORT: Duration = Duration::from_millis(50);

#[cfg(target_os = "linux")]
#[tokio::test]
async fn open_and_show_do_not_stall_current_thread_runtime_timers() {
    let mut rig = Rig::new(vec![
        (Value::Null, multi_goal_running(7, 1)),
        (json!(1), multi_goal_running(8, 2)),
        (json!(2), Value::Null),
    ]);
    let most = busiest(async {
        let opening = rig.open();
        let opened = json!({ "result": { "flow": FLOW } });
        rig.take(methods::UI_FLOW_OPEN, &opened).await;
        opening.await.unwrap().unwrap();
        let done = json!({ "result": null });
        rig.take(methods::UI_FLOW_UPDATE, &done).await;
        rig.map.closed(&json!({ "flow": FLOW }));
    });
    let most = most.await;
    assert!(most < SHORT, "the event loop was busy for {most:?}");
}

fn refusal() -> Value {
    json!({ "error": { "code": INVALID_PARAMS, "message": "no" } })
}

/// What changed may not fit what Ruvi has. The whole map does.
#[tokio::test]
async fn after_a_refused_change_the_whole_map_goes_at_once() {
    let mut rig = Rig::new(vec![
        (
            Value::Null,
            json!({ "agents": one("idle"), "seen": 1, "goals": [goal()] }),
        ),
        (
            json!(1),
            json!({ "agents": one("working"), "seen": 2, "goals": [goal()] }),
        ),
        (json!(2), Value::Null),
    ]);
    let opening = rig.open();
    let opened = json!({ "result": { "flow": FLOW } });
    rig.take(methods::UI_FLOW_OPEN, &opened).await;
    opening.await.unwrap().unwrap();
    let change = rig.take(methods::UI_FLOW_UPDATE, &refusal()).await;
    assert!(change.get("nodes").is_none(), "{change}");
    let done = json!({ "result": null });
    let whole = rig.take(methods::UI_FLOW_UPDATE, &done);
    let whole = tokio::time::timeout(RETRY, whole).await.expect("sent");
    let mut nodes = whole["nodes"].as_array().unwrap().iter();
    assert!(nodes.any(|node| node["title"] == "Do it"), "{whole}");
}

/// The next news sends it again, though the map is still the same.
#[tokio::test]
async fn a_refused_map_goes_again_with_the_next_news() {
    let mut rig = Rig::new(vec![
        (Value::Null, json!({ "agents": one("idle"), "seen": 1 })),
        (json!(1), json!({ "agents": one("working"), "seen": 2 })),
        (json!(2), json!({ "agents": one("working"), "seen": 3 })),
        (json!(3), json!({ "agents": one("working"), "seen": 4 })),
        (json!(4), Value::Null),
    ]);
    let opening = rig.open();
    let opened = json!({ "result": { "flow": FLOW } });
    rig.take(methods::UI_FLOW_OPEN, &opened).await;
    opening.await.unwrap().unwrap();
    // The change, then the whole map.
    rig.take(methods::UI_FLOW_UPDATE, &refusal()).await;
    let refused = rig.take(methods::UI_FLOW_UPDATE, &refusal()).await;
    let done = json!({ "result": null });
    let next = rig.take(methods::UI_FLOW_UPDATE, &done);
    let again = tokio::time::timeout(RETRY, next).await;
    assert_eq!(again.expect("sent again"), refused);
    tokio::time::sleep(GROUPED * 3).await;
    assert!(rig.calls.is_empty(), "Ruvi has it now");
}

fn goal() -> Value {
    json!({ "id": "g", "name": "G", "repoRoot": "/p", "state": "running", "done": 0,
        "place": 1, "chosen": true, "tasks": [{ "id": "t", "goal": "g", "state": "waiting" }] })
}

/// Ruvi refuses a map with a longer first line.
#[tokio::test]
async fn a_long_error_of_the_daemon_is_shown_cut() {
    let mut rig = Rig::new(vec![
        (Value::Null, json!({ "agents": one("idle"), "seen": 1 })),
        (json!(1), json!({ "error": "e".repeat(300) })),
    ]);
    let opening = rig.open();
    let opened = json!({ "result": { "flow": FLOW } });
    rig.take(methods::UI_FLOW_OPEN, &opened).await;
    opening.await.unwrap().unwrap();
    let done = json!({ "result": null });
    let map = rig.take(methods::UI_FLOW_UPDATE, &done).await;
    let text = map["summary"][0]["text"].as_str().unwrap();
    assert!(text.contains("eee"), "{text}");
    assert_eq!(text.chars().count(), MAX_TEXT);
}

#[tokio::test]
async fn an_agent_with_a_card_is_gone_to() {
    let now = json!({ "agents": one("working"), "seen": 1 });
    let mut rig = Rig::new(vec![(Value::Null, now), (json!(1), Value::Null)]);
    let opening = rig.open();
    let opened = json!({ "result": { "flow": FLOW } });
    let map = rig.take(methods::UI_FLOW_OPEN, &opened).await;
    opening.await.unwrap().unwrap();
    let go = tokio::spawn({
        let (map, host) = (rig.map.clone(), rig.host.clone());
        async move {
            // It rests, so it has no card, and the map stays as it is.
            map.go_to_agent(&host, Path::new("/p"), "c-2").await;
            map.go_to_agent(&host, Path::new("/p"), "c-1").await;
        }
    });
    let done = json!({ "result": null });
    let focus = rig.take(methods::UI_FLOW_FOCUS, &done).await;
    assert_eq!(
        focus,
        json!({ "flow": FLOW, "node": map["nodes"][1]["id"] })
    );
    go.await.unwrap();
}

/// What is done has no card: its goal's line says so, not another task's.
#[tokio::test]
async fn a_task_without_a_card_goes_to_the_line_of_its_goal() {
    let task = |n: usize| {
        json!({ "id": format!("t{n}"), "goal": "g", "agent": format!("a-{n}"),
        "state": if n == 0 { "done" } else { "working" } })
    };
    let tasks: Vec<_> = (0..8).map(task).collect();
    let goal = json!({ "id": "g", "name": "G", "repoRoot": "/p", "state": "running", "done": 1,
        "tasks": tasks });
    let now = json!({ "agents": [], "seen": 1, "goals": [goal] });
    let about: crate::team_list::Goal = serde_json::from_value(goal).unwrap();
    let about = OnTeam::of(&about, about.tasks.first());
    let mut rig = Rig::new(vec![(Value::Null, now), (json!(1), Value::Null)]);
    let opening = rig.open();
    let opened = json!({ "result": { "flow": FLOW } });
    let map = rig.take(methods::UI_FLOW_OPEN, &opened).await;
    opening.await.unwrap().unwrap();
    let (at, host) = (rig.map.clone(), rig.host.clone());
    let go = tokio::spawn(async move { at.go_to(&host, &about).await });
    let done = json!({ "result": null });
    let focus = rig.take(methods::UI_FLOW_FOCUS, &done).await;
    let mut nodes = map["nodes"].as_array().unwrap().iter();
    let line = nodes.find(|node| node["title"] == "G").unwrap();
    assert_eq!(focus["node"], line["id"]);
    go.await.unwrap();
}
