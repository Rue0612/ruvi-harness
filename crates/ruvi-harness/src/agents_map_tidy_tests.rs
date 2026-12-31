use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;

fn map(tidy: bool) -> Cards {
    let node = |map: Value| json!({ "id": "a", "actions": [], "card": { "map": map } });
    Cards {
        nodes: vec![node(Value::Null), node(json!("P1"))],
        tasks: std::collections::HashMap::new(),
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
            tasks: std::collections::HashMap::new(),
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
        tasks: std::collections::HashMap::new(),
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
