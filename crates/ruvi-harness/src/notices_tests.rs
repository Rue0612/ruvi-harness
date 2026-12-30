use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use ruvi_plugin_sdk::protocol::{UiPendingItem, methods as host_methods};
use serde_json::Value;

use super::*;
use crate::team_list::OnTeam;
use crate::test_daemon::Ruvi;

fn teams(state: &str, failed: usize) -> Teams {
    let task = json!({ "id": "lua", "goal": "g", "state": "working", "failed": failed });
    let goal = |id: &str, root: &str| {
        json!({ "id": id, "name": "Languages", "repoRoot": root, "state": state, "done": 0,
            "tasks": [task] })
    };
    let told: Value = json!({ "goals": [goal("g-1", "/p"), goal("g-2", "/other")] });
    serde_json::from_value(told).unwrap()
}

fn take(told: &mut Told, teams: &Teams, root: &Path, waits: Vec<Waits>) -> Happened {
    let (happened, snapshot) = told.diff(teams, root, waits);
    if let Some(snapshot) = snapshot {
        told.commit(snapshot);
    }
    happened
}

fn waits(teams: &Teams, id: &str, kind: &str) -> Waits {
    Waits {
        item: UiPendingItem {
            id: id.to_owned(),
            kind: kind.to_owned(),
            text: format!("{id} waits"),
            place: String::new(),
        },
        about: OnTeam::of(&teams.goals[0], None),
        hash: None,
        plan: None,
    }
}

fn texts(happened: &Happened, saved: Saved) -> Vec<String> {
    let messages = happened.messages(saved).into_iter();
    messages.map(|(_, text)| text).collect()
}

#[test]
fn only_what_is_new_is_told_and_once() {
    let (root, all) = (Path::new("/p"), Saved::default());
    let mut told = Told::default();
    let running = teams("running", 0);
    let old = waits(&running, "old", "review");
    let first = take(&mut told, &running, root, vec![old.clone()]);
    assert!(first.is_empty(), "the user could see it already");

    let now = vec![
        old,
        waits(&running, "a", "review"),
        waits(&running, "b", "stuck"),
        waits(&running, "c", "plan"),
    ];
    let new = take(&mut told, &running, root, now.clone());
    assert_eq!(texts(&new, all), ["a waits (and 1 more)", "c waits"]);
    assert!(take(&mut told, &running, root, now).is_empty());

    // The goal of the other project is for its own Ruvi.
    let done = take(&mut told, &teams("done", 0), root, Vec::new());
    assert_eq!(texts(&done, all), ["Languages: done"]);
}

#[test]
fn a_failing_test_is_told_once_at_the_chosen_try() {
    let root = Path::new("/p");
    let mut told = Told::default();
    let mut seen = Vec::new();
    // Some changes are missed, and a new agent of the user starts at 0.
    for failed in [0, 2, 4, 5, 0, 3] {
        let new = take(&mut told, &teams("running", failed), root, Vec::new());
        seen.push(texts(&new, Saved::default()));
    }
    let four = vec!["Languages: lua test failed 4 times".to_owned()];
    let three = vec!["Languages: lua test failed 3 times".to_owned()];
    assert_eq!(seen, [vec![], vec![], four, vec![], vec![], three]);
}

#[test]
fn what_is_off_is_not_told() {
    let running = teams("running", 0);
    let mut told = Told::default();
    take(&mut told, &running, Path::new("/p"), Vec::new());
    let now = vec![waits(&running, "a", "review"), waits(&running, "c", "plan")];
    let new = take(&mut told, &teams("done", 9), Path::new("/p"), now);
    assert_eq!(texts(&new, Saved::default()).len(), 4);
    let off = Saved {
        needs_you: false,
        plan: false,
        done: false,
        failing: None,
    };
    assert_eq!(texts(&new, off), [""; 0]);
}

#[test]
fn failing_test_includes_goal_team_and_test_within_max_message() {
    let root = Path::new("/p");
    let build = |failed: usize, goal_name: &str, test_name: &str| -> Teams {
        serde_json::from_value(json!({
            "areas": [{ "repoRoot": "/p", "id": "a-1", "name": "Parser", "place": 1 }],
            "goals": [{
                "id": "g-1",
                "name": goal_name,
                "repoRoot": "/p",
                "state": "running",
                "done": 0,
                "areas": [{ "id": "a-1", "place": 1 }],
                "tasks": [{
                    "id": "task-123",
                    "goal": "g-1",
                    "state": "working",
                    "area": "a-1",
                    "test": test_name,
                    "failed": failed
                }]
            }]
        }))
        .unwrap()
    };
    let mut told = Told::default();
    take(
        &mut told,
        &build(0, "Languages", "lua_parses"),
        root,
        Vec::new(),
    );
    let new = take(
        &mut told,
        &build(3, "Languages", "lua_parses"),
        root,
        Vec::new(),
    );
    assert_eq!(
        texts(&new, Saved::default()),
        ["Languages (Parser): test lua_parses failed 3 times"]
    );

    let long_goal = "G".repeat(200);
    let long_test = "T".repeat(200);
    let mut told = Told::default();
    take(
        &mut told,
        &build(0, &long_goal, &long_test),
        root,
        Vec::new(),
    );
    let new = take(
        &mut told,
        &build(3, &long_goal, &long_test),
        root,
        Vec::new(),
    );
    let msgs = texts(&new, Saved::default());
    assert_eq!(msgs.len(), 1);
    assert!(msgs[0].chars().count() <= MAX_MESSAGE, "{}", msgs[0].len());
    assert!(!msgs[0].contains('\n'));
}

#[tokio::test]
async fn failing_notice_list_keeps_told_uncommitted_for_next_poll() {
    use std::io::{BufRead, BufReader, Write};

    let dir = tempfile::tempdir().unwrap();
    let socket_path = dir.path().join(DEFAULT_SOCKET_NAME);
    let listener = DaemonSocket::bind(&socket_path).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_bg = Arc::clone(&calls);
    std::thread::spawn(move || {
        while let Ok(mut stream) = listener.accept() {
            let calls_bg = Arc::clone(&calls_bg);
            std::thread::spawn(move || {
                let mut line = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                if reader.read_line(&mut line).is_ok()
                    && let Ok(req) = serde_json::from_str::<Value>(&line)
                {
                    let n = calls_bg.fetch_add(1, Ordering::SeqCst);
                    let resp = if n == 0 {
                        json!({
                            "id": req["id"],
                            "error": { "code": -32000, "message": "temporary error" }
                        })
                    } else {
                        json!({ "id": req["id"], "result": Saved::default() })
                    };
                    let _ = writeln!(stream, "{resp}");
                }
            });
        }
    });

    let root = Path::new("/p");
    let socket: Daemon = socket_path.into();
    let mut ruvi = Ruvi::new();
    let mut told = Told::default();
    let (first, snap) = told.diff(&teams("running", 0), root, Vec::new());
    assert!(first.is_empty());
    assert!(snap.is_none());

    // Poll 2: goal finishes, but `notice/list` fails -> watermark stays uncommitted.
    let done = teams("done", 0);
    let (happened, snap) = told.diff(&done, root, Vec::new());
    assert!(!happened.is_empty());
    assert!(snap.is_some());
    assert!(!happened.tell(&ruvi.host, &socket).await);
    assert!(ruvi.is_quiet());

    // Poll 3: `notice/list` succeeds -> missed alert is delivered and watermark commits.
    let (happened, snap) = told.diff(&done, root, Vec::new());
    assert!(!happened.is_empty());
    let host = ruvi.host.clone();
    let sock = socket.clone();
    let telling = tokio::spawn(async move { happened.tell(&host, &sock).await });
    let shown = ruvi.take(host_methods::UI_NOTIFY, &Value::Null).await;
    assert_eq!(shown["message"], "Languages: done");
    assert!(telling.await.unwrap());
    told.commit(snap.unwrap());

    // Poll 4: already committed -> nothing new to tell.
    let (after, _) = told.diff(&done, root, Vec::new());
    assert!(after.is_empty());
}
