use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use ruvi_plugin_sdk::protocol::methods;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::super::Open;
use super::*;
use crate::team_places::Slot;
use crate::team_together::Board;

const FLOW: u64 = 7;

fn map(tidy: bool) -> Cards {
    let node = |map: Value| json!({ "id": "a", "actions": [], "card": { "map": map } });
    Cards {
        nodes: vec![node(Value::Null), node(json!("P1"))],
        tidy: tidy.then(Tidy::default),
        ..Cards::default()
    }
}

/// The ids and keys of the actions of each card.
fn actions(map: &Cards) -> Vec<Vec<(String, String)>> {
    let of = |action: &Value| {
        let text = |name: &str| action[name].as_str().unwrap_or_default().to_owned();
        (text("id"), text("key"))
    };
    let nodes = map.nodes.iter();
    nodes
        .map(|node| node["actions"].as_array().unwrap().iter().map(of).collect())
        .collect()
}

fn tidy_board(a: Slot, b: Slot, goal: Slot) -> Tidy {
    let mut board = Board::default();
    board.teams.insert("a".to_owned(), a);
    board.teams.insert("b".to_owned(), b);
    board.busy.extend(["a".to_owned(), "b".to_owned()]);
    board
        .goals
        .push((vec!["a".to_owned(), "b".to_owned()], goal));
    Tidy {
        root: PathBuf::from("/p"),
        board,
        goals: vec!["g".to_owned()],
    }
}

fn messy_tidy() -> Tidy {
    tidy_board((-1, -2), (1, 2), (-1, 3))
}

fn already_tidy() -> Tidy {
    tidy_board((0, -1), (-1, 0), (-1, -1))
}

fn open_map_with_socket(flow: u64, tidy: Option<Tidy>, socket: PathBuf) -> AgentsMap {
    let map = AgentsMap::default();
    *map.lock() = Some(Open {
        flow,
        agents: HashMap::new(),
        elsewhere: HashMap::new(),
        teams: HashMap::new(),
        tidy,
        socket: socket.into(),
    });
    map
}

/// A fake Ruvi host that acknowledges `ui/notify` calls and records them.
fn notify_host() -> (Host, tokio::task::JoinHandle<Vec<Value>>) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    let host = Host::new(tx);
    let reply_host = host.clone();
    let collector = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some(call) = rx.recv().await {
            if call.is_null() {
                break;
            }
            assert_eq!(call["method"], methods::UI_NOTIFY);
            reply_host.complete(&json!({ "id": call["id"], "result": null }));
            seen.push(call["params"].clone());
        }
        seen
    });
    (host, collector)
}

#[test]
fn the_cards_of_the_projects_map_tidy_it_and_put_it_back() {
    let keys = KeysConfig::default();
    let mut first = map(true);
    keys_on(&mut first, &keys, false);
    let tidy = (TIDY.to_owned(), "T".to_owned());
    assert_eq!(actions(&first), [vec![tidy.clone()], vec![]]);

    let mut after = map(true);
    keys_on(&mut after, &keys, true);
    let untidy = (UNTIDY.to_owned(), "U".to_owned());
    assert_eq!(actions(&after), [vec![tidy, untidy], vec![]]);
}

#[test]
fn a_map_without_teams_has_no_such_keys() {
    let mut none = map(false);
    keys_on(&mut none, &KeysConfig::default(), true);
    assert_eq!(actions(&none), [vec![], vec![]]);
}

#[tokio::test]
async fn noop_tidy_restores_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let map = open_map_with_socket(FLOW, Some(already_tidy()), dir.path().join("missing.sock"));
    let (host, notices) = notify_host();

    map.tidy(&host).await;
    host.close();

    assert!(map.lock().as_ref().unwrap().tidy.is_some());
    assert_eq!(map.undo().len(), 0);
    let notices = notices.await.unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0]["message"], "the map is tidy already");
}

#[tokio::test]
async fn untidy_with_empty_undo_stack_restores_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let map = open_map_with_socket(FLOW, Some(messy_tidy()), dir.path().join("missing.sock"));
    let (host, notices) = notify_host();

    map.untidy(&host).await;
    host.close();

    assert!(map.lock().as_ref().unwrap().tidy.is_some());
    assert_eq!(map.undo().len(), 0);
    assert_eq!(notices.await.unwrap().len(), 0);
}

#[tokio::test]
async fn untidy_with_only_gone_cards_restores_snapshot_without_rpc() {
    let dir = tempfile::tempdir().unwrap();
    let map = open_map_with_socket(FLOW, Some(messy_tidy()), dir.path().join("missing.sock"));
    map.undo().push(Born {
        root: PathBuf::from("/p"),
        teams: BTreeMap::from([("gone-team".to_owned(), 1)]),
        goals: BTreeMap::from([("gone-goal".to_owned(), 2)]),
    });
    let (host, notices) = notify_host();

    map.untidy(&host).await;
    host.close();

    assert!(map.lock().as_ref().unwrap().tidy.is_some());
    assert_eq!(map.undo().len(), 0);
    assert_eq!(notices.await.unwrap().len(), 0);
}

#[tokio::test]
async fn tidy_error_restores_snapshot_and_drops_undo_entry() {
    let dir = tempfile::tempdir().unwrap();
    let map = open_map_with_socket(FLOW, Some(messy_tidy()), dir.path().join("missing.sock"));
    let (host, notices) = notify_host();

    map.tidy(&host).await;
    host.close();

    assert!(map.lock().as_ref().unwrap().tidy.is_some());
    assert_eq!(map.undo().len(), 0);
    let notices = notices.await.unwrap();
    assert_eq!(notices.len(), 1);
    assert!(
        notices[0]["message"]
            .as_str()
            .unwrap()
            .starts_with("the map was not tidied:")
    );
}

#[tokio::test]
async fn untidy_error_restores_snapshot_and_undo_entry() {
    let dir = tempfile::tempdir().unwrap();
    let map = open_map_with_socket(FLOW, Some(messy_tidy()), dir.path().join("missing.sock"));
    let entry = Born {
        root: PathBuf::from("/p"),
        teams: BTreeMap::from([("a".to_owned(), 1)]),
        goals: BTreeMap::from([("g".to_owned(), 2)]),
    };
    map.undo().push(entry.clone());
    let (host, notices) = notify_host();

    map.untidy(&host).await;
    host.close();

    assert!(map.lock().as_ref().unwrap().tidy.is_some());
    assert_eq!(*map.undo(), vec![entry]);
    let notices = notices.await.unwrap();
    assert_eq!(notices.len(), 1);
    assert!(
        notices[0]["message"]
            .as_str()
            .unwrap()
            .starts_with("the map was not put back:")
    );
}

#[test]
fn restore_tidy_skips_when_newer_snapshot_or_flow_exists() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon.sock");
    let newer = Tidy {
        root: PathBuf::from("/newer"),
        ..Tidy::default()
    };
    let stale = Tidy {
        root: PathBuf::from("/stale"),
        ..Tidy::default()
    };

    // Newer redraw already populated open.tidy for the same flow.
    let map = open_map_with_socket(FLOW, Some(newer.clone()), socket.clone());
    map.not_moved(FLOW, stale.clone());
    assert_eq!(
        map.lock().as_ref().unwrap().tidy.as_ref().unwrap().root,
        newer.root
    );

    // Map was reopened under a different flow with empty tidy.
    let map = open_map_with_socket(FLOW + 1, None, socket);
    map.not_moved(FLOW, stale.clone());
    assert!(map.lock().as_ref().unwrap().tidy.is_none());

    // Map was closed.
    let map = AgentsMap::default();
    map.not_moved(FLOW, stale);
    assert!(map.lock().is_none());
}

#[test]
fn tidy_does_not_stall_current_thread_runtime_timers() {
    use std::io::{BufRead, BufReader, Write};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
    use tokio::sync::mpsc;

    use crate::agents_map::Open;
    use crate::team_together::Board;

    let mut board = Board::default();
    let specs = [
        ["t0", "t1", "t2"],
        ["t1", "t2", "t3"],
        ["t2", "t3", "t4"],
        ["t3", "t4", "t5"],
        ["t4", "t5", "t6"],
        ["t5", "t6", "t7"],
        ["t6", "t7", "t8"],
        ["t7", "t8", "t9"],
        ["t8", "t9", "t0"],
        ["t9", "t0", "t1"],
        ["t0", "t3", "t6"],
        ["t1", "t4", "t7"],
    ];
    let mut goal_ids = Vec::new();
    for (idx, members) in specs.iter().enumerate() {
        let names: Vec<String> = members.iter().map(|s| (*s).to_owned()).collect();
        board.add_goal(&names).unwrap();
        goal_ids.push(format!("g{idx}"));
    }
    let tidy_state = Tidy {
        root: PathBuf::from("/p"),
        board,
        goals: goal_ids,
    };

    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join(DEFAULT_SOCKET_NAME);
    let listener = DaemonSocket::bind(&socket).unwrap();
    std::thread::spawn(move || {
        if let Ok(mut stream) = listener.accept() {
            let mut line = String::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let _ = reader.read_line(&mut line);
            if let Ok(req) = serde_json::from_str::<Value>(&line) {
                let _ = writeln!(stream, "{}", json!({ "id": req["id"], "result": null }));
            }
        }
    });

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (tx, _rx) = mpsc::unbounded_channel();
        let host = Host::new(tx);
        let agents_map = AgentsMap::default();
        *agents_map.lock() = Some(Open {
            flow: 1,
            agents: std::collections::HashMap::new(),
            elsewhere: std::collections::HashMap::new(),
            teams: std::collections::HashMap::new(),
            tidy: Some(tidy_state),
            socket: socket.into(),
        });

        let stop = Arc::new(AtomicBool::new(false));
        let ticks = Arc::new(AtomicUsize::new(0));
        let max_gap_ms = Arc::new(AtomicU64::new(0));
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

        agents_map.tidy(&host).await;
        stop.store(true, Ordering::Relaxed);
        ticker.await.unwrap();

        assert!(
            ticks.load(Ordering::Relaxed) >= 3,
            "10 ms timer should keep firing while tidy runs off the runtime thread"
        );
        assert!(
            max_gap_ms.load(Ordering::Relaxed) < 100,
            "event loop stalled for {} ms during tidy",
            max_gap_ms.load(Ordering::Relaxed)
        );
    });
}

/// A map that is tidy already is not drawn again, so its keys have to go on
/// working without that.
#[tokio::test]
async fn the_keys_work_again_after_a_press_that_moves_nothing() {
    use crate::agents_map::Open;
    use crate::test_daemon::Ruvi;

    let mut ruvi = Ruvi::new();
    let agents_map = AgentsMap::default();
    *agents_map.lock() = Some(Open {
        flow: 1,
        agents: std::collections::HashMap::new(),
        elsewhere: std::collections::HashMap::new(),
        teams: std::collections::HashMap::new(),
        tidy: Some(Tidy::default()),
        socket: PathBuf::from("/nowhere/daemon.sock").into(),
    });
    let host = ruvi.host.clone();
    // Nothing to put back yet: this takes nothing from the next press.
    agents_map.untidy(&host).await;
    for _ in 0..2 {
        assert!(agents_map.lock().as_ref().unwrap().tidy.is_some());
        let answer = json!(null);
        let ((), told) = tokio::join!(agents_map.tidy(&host), ruvi.take("ui/notify", &answer));
        assert_eq!(told["message"], "the map is tidy already");
    }
}

/// An open map of the project that can be tidied, with a daemon nobody is at.
fn open_map(flow: u64, tidy: Option<Tidy>) -> crate::agents_map::Open {
    crate::agents_map::Open {
        flow,
        agents: std::collections::HashMap::new(),
        elsewhere: std::collections::HashMap::new(),
        teams: std::collections::HashMap::new(),
        tidy,
        socket: PathBuf::from("/nowhere/daemon.sock").into(),
    }
}

#[tokio::test]
async fn a_put_back_that_fails_can_be_pressed_again() {
    use crate::test_daemon::Ruvi;

    let mut ruvi = Ruvi::new();
    let agents_map = AgentsMap::default();
    let tidy = Tidy {
        goals: vec!["g".to_owned()],
        ..Tidy::default()
    };
    *agents_map.lock() = Some(open_map(1, Some(tidy)));
    agents_map.undo().push(Born {
        root: PathBuf::from("/p"),
        teams: std::collections::BTreeMap::new(),
        goals: std::collections::BTreeMap::from([("g".to_owned(), 2)]),
    });
    let host = ruvi.host.clone();
    let answer = json!(null);
    let ((), told) = tokio::join!(agents_map.untidy(&host), ruvi.take("ui/notify", &answer));
    let message = told["message"].as_str().unwrap();
    assert!(
        message.starts_with("the map was not put back:"),
        "{message}"
    );
    assert_eq!(agents_map.undo().len(), 1);
}

#[tokio::test]
async fn a_press_does_not_give_its_map_to_one_opened_meanwhile() {
    use crate::test_daemon::Ruvi;

    let mut ruvi = Ruvi::new();
    let agents_map = AgentsMap::default();
    *agents_map.lock() = Some(open_map(1, Some(Tidy::default())));
    let host = ruvi.host.clone();
    let answer = json!(null);
    // `join!` starts the press first, so the other map opens while it works.
    let ((), (), _) = tokio::join!(
        agents_map.tidy(&host),
        async { *agents_map.lock() = Some(open_map(2, None)) },
        ruvi.take("ui/notify", &answer)
    );
    assert!(agents_map.lock().as_ref().unwrap().tidy.is_none());
}
