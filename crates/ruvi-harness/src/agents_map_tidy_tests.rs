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

fn open_map(flow: u64, tidy: Option<Tidy>, socket: PathBuf) -> AgentsMap {
    let map = AgentsMap::default();
    *map.lock() = Some(Open {
        flow,
        agents: HashMap::new(),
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
    let map = open_map(FLOW, Some(already_tidy()), dir.path().join("missing.sock"));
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
    let map = open_map(FLOW, Some(messy_tidy()), dir.path().join("missing.sock"));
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
    let map = open_map(FLOW, Some(messy_tidy()), dir.path().join("missing.sock"));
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
    let map = open_map(FLOW, Some(messy_tidy()), dir.path().join("missing.sock"));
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
    let map = open_map(FLOW, Some(messy_tidy()), dir.path().join("missing.sock"));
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
    let map = open_map(FLOW, Some(newer.clone()), socket.clone());
    map.restore_tidy(FLOW, stale.clone());
    assert_eq!(
        map.lock().as_ref().unwrap().tidy.as_ref().unwrap().root,
        newer.root
    );

    // Map was reopened under a different flow with empty tidy.
    let map = open_map(FLOW + 1, None, socket);
    map.restore_tidy(FLOW, stale.clone());
    assert!(map.lock().as_ref().unwrap().tidy.is_none());

    // Map was closed.
    let map = AgentsMap::default();
    map.restore_tidy(FLOW, stale);
    assert!(map.lock().is_none());
}
