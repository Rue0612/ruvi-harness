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

#[cfg(target_os = "linux")]
#[tokio::test]
async fn tidy_does_not_stall_current_thread_runtime_timers() {
    use std::io::{BufRead, BufReader, Write};

    use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
    use tokio::sync::mpsc;

    use crate::agents_map::Open;
    use crate::agents_map::tests::{SHORT, busiest};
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

    let (tx, _rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let agents_map = AgentsMap::default();
    *agents_map.lock() = Some(Open {
        flow: 1,
        scopes: std::collections::HashMap::new(),
        agents: std::collections::HashMap::new(),
        elsewhere: std::collections::HashMap::new(),
        teams: std::collections::HashMap::new(),
        tasks: std::collections::HashMap::new(),
        tidy: Some(tidy_state),
        socket: socket.into(),
    });
    let most = busiest(agents_map.tidy(&host)).await;
    assert!(most < SHORT, "the event loop was busy for {most:?}");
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
        scopes: std::collections::HashMap::new(),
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

/// An open map of the project that can be tidied, with a daemon nobody is at.
fn open_map(flow: u64, tidy: Option<Tidy>) -> crate::agents_map::Open {
    crate::agents_map::Open {
        flow,
        scopes: std::collections::HashMap::new(),
        agents: std::collections::HashMap::new(),
        elsewhere: std::collections::HashMap::new(),
        teams: std::collections::HashMap::new(),
        tidy,
        tasks: std::collections::HashMap::new(),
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
