//! Tests for [`AgentListWatcher`]: shared single-connection streaming across
//! `TeamWaits` and `AgentsMap`, rapid map open/close cycles, daemon restart
//! recovery, and on-demand lifecycle.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ruvi_harnessd::config::KeysConfig;
use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use ruvi_plugin_sdk::protocol::methods;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::*;
use crate::agents_map::AgentsMap;
use crate::chat::Chats;
use crate::home_facts::Place;
use crate::team_waits::TeamWaits;
use crate::test_daemon::Ruvi;

fn agents_only_payload(state: &str, seen: u64) -> Value {
    json!({
        "agents": [{ "id": "c-1", "repoRoot": "/p", "worktree": "/wt/c-1",
            "state": state, "task": "Work", "now": null }],
        "seen": seen,
    })
}

fn team_snapshot_payload(state: &str, seen: u64, task_state: &str) -> Value {
    json!({
        "agents": [{ "id": "c-1", "repoRoot": "/p", "worktree": "/wt/c-1",
            "state": state, "task": "Work", "now": null }],
        "areas": [{ "repoRoot": "/p", "id": "lsp", "name": "Servers", "place": 1 }],
        "goals": [{
            "id": "g-1", "name": "Goal", "repoRoot": "/p", "state": "running", "done": 0,
            "areas": [{ "id": "lsp", "place": 1 }],
            "tasks": [{ "id": "lua", "goal": "g", "state": task_state, "area": "lsp", "agent": "c-1" }],
        }],
        "seen": seen,
    })
}

struct CountingDaemon {
    accepted: Arc<AtomicUsize>,
    active: Arc<AtomicUsize>,
    requests: Arc<AtomicUsize>,
}

/// Spawns a fake daemon that counts accepted/active `agent/list` connections
/// and serves a scripted sequence of `(expected_seen, response_or_hold)` on
/// each `agent/list` connection. Non-`agent/list` requests (such as
/// `team/set_places`) are answered with `{}` without affecting `agent/list`
/// counters.
fn spawn_counting_daemon(dir: &Path, script: Vec<(Value, Value)>) -> CountingDaemon {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    let (accepted, active, requests) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
    );
    let (acc, act, req, script) = (
        Arc::clone(&accepted),
        Arc::clone(&active),
        Arc::clone(&requests),
        Arc::new(script),
    );
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept_verified() {
            let (acc, act, req, script) = (
                Arc::clone(&acc),
                Arc::clone(&act),
                Arc::clone(&req),
                Arc::clone(&script),
            );
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if !matches!(reader.read_line(&mut line), Ok(n) if n > 0) {
                    return;
                }
                let first: Value = serde_json::from_str(&line).unwrap();
                if first["method"] != "agent/list" {
                    let _ = writeln!(stream, "{}", json!({ "id": first["id"], "result": {} }));
                    return;
                }
                acc.fetch_add(1, Ordering::SeqCst);
                act.fetch_add(1, Ordering::SeqCst);
                let mut pending = Some(first);
                for (expected_seen, answer) in script.iter() {
                    let request = if let Some(req_val) = pending.take() {
                        req_val
                    } else {
                        let mut next = String::new();
                        if !matches!(reader.read_line(&mut next), Ok(n) if n > 0) {
                            break;
                        }
                        serde_json::from_str(&next).unwrap()
                    };
                    assert_eq!(request["method"], "agent/list");
                    assert_eq!(request["params"]["seen"], *expected_seen);
                    req.fetch_add(1, Ordering::SeqCst);
                    if answer.is_null() {
                        // Simulate LIST_WAIT by blocking until client closes.
                        let mut eof = String::new();
                        let _ = reader.read_line(&mut eof);
                        break;
                    }
                    let reply = json!({ "id": request["id"], "result": answer });
                    if writeln!(stream, "{reply}").is_err() {
                        break;
                    }
                }
                act.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    CountingDaemon {
        accepted,
        active,
        requests,
    }
}

#[cfg(target_os = "linux")]
fn thread_count() -> usize {
    std::fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("Threads:"))
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

/// Re-executes `test_name` alone in a child process so `/proc/self/status`
/// `Threads:` is not polluted by unrelated parallel unit tests.
#[cfg(target_os = "linux")]
fn run_isolated(test_name: &str) -> bool {
    const ENV: &str = "RUVI_HARNESS_ISOLATED_THREAD_TEST";
    if std::env::var_os(ENV).is_some() {
        return false;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture", "--test-threads=1"])
        .env(ENV, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "isolated `{test_name}` failed:\n{stdout}\n{stderr}"
    );
    true
}

#[tokio::test]
async fn team_waits_and_agents_map_share_one_persistent_connection() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = spawn_counting_daemon(
        dir.path(),
        vec![
            (Value::Null, team_snapshot_payload("idle", 1, "working")),
            (
                json!(1),
                team_snapshot_payload("working", 2, "needs_review"),
            ),
            (json!(2), team_snapshot_payload("waiting", 3, "stuck")),
            (json!(3), Value::Null),
        ],
    );
    let socket = dir.path().join(DEFAULT_SOCKET_NAME);
    let watcher = AgentListWatcher::with_timings(Timings {
        grouped: Duration::from_millis(20),
        retry: Duration::from_millis(100),
        idle_grace: Duration::from_secs(2),
    });

    let waits = TeamWaits::with_watcher(watcher.clone());
    let map = AgentsMap::with_watcher(watcher.clone());
    let mut ruvi_waits = Ruvi::new();
    let mut ruvi_map = Ruvi::new();

    let following = tokio::spawn(waits.clone().follow(
        ruvi_waits.host.clone(),
        Chats::default(),
        "/p".into(),
        socket.clone(),
    ));

    let place = Place {
        root: Some("/p".into()),
        data_dir: dir.path().to_owned(),
        socket,
    };
    let opening = tokio::spawn({
        let (map, host) = (map.clone(), ruvi_map.host.clone());
        async move {
            map.open(&host, Chats::default(), place, &KeysConfig::default())
                .await
        }
    });
    let _ = ruvi_map
        .take(methods::UI_FLOW_OPEN, &json!({ "flow": 10 }))
        .await;
    opening.await.unwrap().unwrap();

    // Wait for TeamWaits to observe the needs_review/stuck updates.
    let pending = ruvi_waits.take(methods::UI_PENDING, &Value::Null).await;
    assert_ne!(pending["items"].as_array().unwrap().len(), 0);

    // Wait for AgentsMap to receive at least one live update on the shared stream.
    let _update = ruvi_map.take(methods::UI_FLOW_UPDATE, &Value::Null).await;

    // Wait until all 3 scripted responses have been served on the single socket.
    for _ in 0..40 {
        if daemon.requests.load(Ordering::SeqCst) >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // Closing the map keeps TeamWaits on the exact same connection.
    map.closed(&json!({ "flow": 10 }));
    tokio::time::sleep(Duration::from_millis(50)).await;

    assert_eq!(daemon.accepted.load(Ordering::SeqCst), 1);
    assert!(daemon.requests.load(Ordering::SeqCst) >= 3);

    following.abort();
    watcher.stop();
}

#[tokio::test]
async fn rapid_map_open_and_close_keeps_one_connection_and_no_thread_growth() {
    #[cfg(target_os = "linux")]
    if run_isolated(
        "agent_list_watcher::tests::rapid_map_open_and_close_keeps_one_connection_and_no_thread_growth",
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let daemon = spawn_counting_daemon(
        dir.path(),
        vec![
            (Value::Null, agents_only_payload("idle", 1)),
            (json!(1), Value::Null),
        ],
    );
    let watcher = AgentListWatcher::default();
    let map = AgentsMap::with_watcher(watcher.clone());
    let (tx, mut calls) = mpsc::unbounded_channel();
    let host = ruvi_plugin_sdk::tokio::host::Host::new(tx);
    let place = Place {
        root: Some("/p".into()),
        data_dir: dir.path().to_owned(),
        socket: dir.path().join(DEFAULT_SOCKET_NAME),
    };

    let open_once = || {
        let (map, host, place) = (map.clone(), host.clone(), place.clone());
        tokio::spawn(async move {
            map.open(&host, Chats::default(), place, &KeysConfig::default())
                .await
        })
    };

    // Warm up once so any Tokio runtime worker/helper threads are already alive.
    let opening = open_once();
    let call = calls.recv().await.unwrap();
    assert_eq!(call["method"], methods::UI_FLOW_OPEN);
    host.complete(&json!({ "id": call["id"], "result": { "flow": 1 } }));
    opening.await.unwrap().unwrap();
    map.closed(&json!({ "flow": 1 }));
    tokio::task::yield_now().await;

    #[cfg(target_os = "linux")]
    let threads_before = thread_count();

    for flow in 2..=11 {
        let opening = open_once();
        let call = calls.recv().await.unwrap();
        assert_eq!(call["method"], methods::UI_FLOW_OPEN);
        host.complete(&json!({ "id": call["id"], "result": { "flow": flow } }));
        opening.await.unwrap().unwrap();
        map.closed(&json!({ "flow": flow }));
        tokio::task::yield_now().await;
    }

    assert!(daemon.active.load(Ordering::SeqCst) <= 1);
    assert_eq!(daemon.accepted.load(Ordering::SeqCst), 1);
    #[cfg(target_os = "linux")]
    assert!(
        thread_count() <= threads_before,
        "client thread count grew (before={threads_before}, after={})",
        thread_count()
    );
    watcher.stop();
}

#[tokio::test]
async fn watcher_recovers_after_daemon_restart_and_resets_seen() {
    let dir = tempfile::tempdir().unwrap();
    let listener = DaemonSocket::bind(dir.path().join(DEFAULT_SOCKET_NAME)).unwrap();
    let accepted = Arc::new(AtomicUsize::new(0));
    let acc = Arc::clone(&accepted);
    std::thread::spawn(move || {
        let serve_one = |state: &str, hold: bool| {
            let (mut stream, _) = listener.accept_verified().unwrap();
            acc.fetch_add(1, Ordering::SeqCst);
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["params"]["seen"], Value::Null);
            let reply = json!({ "id": req["id"], "result": agents_only_payload(state, 1) });
            writeln!(stream, "{reply}").unwrap();
            if hold {
                let mut eof = String::new();
                let _ = reader.read_line(&mut eof);
            }
        };
        serve_one("idle", false);
        serve_one("working", true);
    });

    let watcher = AgentListWatcher::with_timings(Timings {
        grouped: Duration::from_millis(15),
        retry: Duration::from_millis(40),
        idle_grace: Duration::from_millis(50),
    });
    let mut sub = watcher.subscribe(dir.path().join(DEFAULT_SOCKET_NAME));

    let first = sub.initial().await.unwrap();
    assert_eq!(first.seen, 1);

    // Next change is the EOF error from the first connection closing.
    sub.changed().await.unwrap();
    assert!(sub.latest().unwrap().is_err());

    // After retry delay, watcher reconnects with seen = None and broadcasts Ok.
    sub.changed().await.unwrap();
    let recovered = sub.latest().unwrap().unwrap();
    assert_eq!(recovered.seen, 1);
    assert_eq!(accepted.load(Ordering::SeqCst), 2);
    watcher.stop();
}

#[tokio::test]
async fn watcher_starts_on_first_subscribe_and_stops_after_idle_grace() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = spawn_counting_daemon(
        dir.path(),
        vec![
            (Value::Null, agents_only_payload("idle", 1)),
            (json!(1), Value::Null),
        ],
    );
    let watcher = AgentListWatcher::with_timings(Timings {
        grouped: Duration::from_millis(15),
        retry: Duration::from_millis(50),
        idle_grace: Duration::from_millis(60),
    });

    assert!(!watcher.is_running());
    assert_eq!(daemon.accepted.load(Ordering::SeqCst), 0);

    let mut sub = watcher.subscribe(dir.path().join(DEFAULT_SOCKET_NAME));
    let snap = sub.initial().await.unwrap();
    assert_eq!(snap.seen, 1);
    assert!(watcher.is_running());
    assert_eq!(daemon.accepted.load(Ordering::SeqCst), 1);

    drop(sub);
    // Wait past idle_grace for the watcher to stop and close the socket.
    for _ in 0..40 {
        if !watcher.is_running() && daemon.active.load(Ordering::SeqCst) == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(!watcher.is_running());
    assert_eq!(daemon.active.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn team_waits_refresh_reuses_cached_snapshot_without_new_connection() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = spawn_counting_daemon(
        dir.path(),
        vec![
            (
                Value::Null,
                team_snapshot_payload("idle", 1, "needs_review"),
            ),
            (json!(1), Value::Null),
        ],
    );
    let socket = dir.path().join(DEFAULT_SOCKET_NAME);
    let watcher = AgentListWatcher::default();
    let waits = TeamWaits::with_watcher(watcher.clone());
    let ruvi = Ruvi::new();
    let chats = Chats::default();

    // First refresh fetches via the shared watcher.
    waits.refresh(&ruvi.host, &chats, &socket).await;
    assert!(waits.find("g-1/lua").is_some());
    assert_eq!(daemon.accepted.load(Ordering::SeqCst), 1);

    // Second refresh while watcher holds the connection reads the cached
    // snapshot immediately without opening another connection.
    waits.refresh(&ruvi.host, &chats, &socket).await;
    assert_eq!(daemon.accepted.load(Ordering::SeqCst), 1);
    watcher.stop();
}

#[tokio::test]
async fn steady_state_burst_uses_one_connection_and_zero_extra_threads() {
    #[cfg(target_os = "linux")]
    if run_isolated(
        "agent_list_watcher::tests::steady_state_burst_uses_one_connection_and_zero_extra_threads",
    ) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let script: Vec<_> = (1_u64..=8)
        .map(|n| {
            let expected = if n == 1 { Value::Null } else { json!(n - 1) };
            let state = if n % 2 == 0 { "working" } else { "idle" };
            (expected, agents_only_payload(state, n))
        })
        .chain(std::iter::once((json!(8), Value::Null)))
        .collect();
    let daemon = spawn_counting_daemon(dir.path(), script);
    let socket = dir.path().join(DEFAULT_SOCKET_NAME);
    let watcher = AgentListWatcher::default();
    let waits = TeamWaits::with_watcher(watcher.clone());
    let map = AgentsMap::with_watcher(watcher.clone());
    let ruvi_waits = Ruvi::new();
    let mut ruvi_map = Ruvi::new();

    let following = tokio::spawn(waits.follow(
        ruvi_waits.host.clone(),
        Chats::default(),
        "/p".into(),
        socket.clone(),
    ));
    let place = Place {
        root: Some("/p".into()),
        data_dir: dir.path().to_owned(),
        socket,
    };
    let opening = tokio::spawn({
        let (map, host) = (map.clone(), ruvi_map.host.clone());
        async move {
            map.open(&host, Chats::default(), place, &KeysConfig::default())
                .await
        }
    });
    let _ = ruvi_map
        .take(methods::UI_FLOW_OPEN, &json!({ "flow": 20 }))
        .await;
    opening.await.unwrap().unwrap();

    #[cfg(target_os = "linux")]
    let threads_before = thread_count();

    for _ in 0..5 {
        let _ = ruvi_map.take(methods::UI_FLOW_UPDATE, &Value::Null).await;
    }

    assert_eq!(daemon.accepted.load(Ordering::SeqCst), 1);
    assert!(daemon.requests.load(Ordering::SeqCst) >= 6);
    #[cfg(target_os = "linux")]
    assert!(
        thread_count() <= threads_before,
        "thread count grew during burst (before={threads_before}, after={})",
        thread_count()
    );

    map.closed(&json!({ "flow": 20 }));
    following.abort();
    watcher.stop();
}
