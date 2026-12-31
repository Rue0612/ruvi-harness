//! The window of AI models against a fake daemon.

use std::sync::mpsc as std_mpsc;

use super::*;
use crate::test_daemon::{Ruvi, fake, serve};
use ruvi_plugin_sdk::protocol::methods as host_methods;

const VIEW: u64 = 5;

fn list() -> Value {
    json!({
        "default": { "agent": "claude", "model": "sonnet" },
        "agents": [{ "id": "claude", "models": ["opus", "sonnet"] }],
    })
}

fn cold_list() -> Value {
    json!({
        "default": { "agent": "claude", "model": "sonnet" },
        "agents": [{ "id": "claude", "models": [] }],
    })
}

fn press_on(view: u64, action: &str, line: usize) -> Value {
    json!({ "view": view, "action": action, "line": line })
}

fn press(action: &str, line: usize) -> Value {
    press_on(VIEW, action, line)
}

fn text(view: &Value, line: usize) -> String {
    let spans = view["lines"][line].as_array().unwrap().iter();
    spans.map(|s| s["text"].as_str().unwrap()).collect()
}

fn all_text(view: &Value) -> String {
    let count = view["lines"].as_array().unwrap().len();
    (0..count)
        .map(|i| text(view, i))
        .collect::<Vec<_>>()
        .join("\n")
}

fn cursor(view: &Value) -> Option<usize> {
    view["cursor"].as_u64().map(|n| usize::try_from(n).unwrap())
}

async fn open(dir: &std::path::Path, ruvi: &mut Ruvi, one: Option<For>) -> (ModelsView, Value) {
    let view = ModelsView::default();
    let (shown, host) = (view.clone(), ruvi.host.clone());
    let socket = dir.join("daemon.sock").into();
    let opening =
        tokio::spawn(async move { shown.show(&host, socket, KeysConfig::default(), one).await });
    let opened = ruvi
        .take(host_methods::UI_OPEN, &json!({ "view": VIEW }))
        .await;
    opening.await.unwrap();
    (view, opened)
}

/// From the home: a role, then its models, and the choice goes to the daemon.
#[tokio::test]
async fn the_home_window_picks_a_model_for_a_role() {
    let dir = tempfile::tempdir().unwrap();
    let asked = fake(dir.path(), &[("model/list", list()), ("model/set", list())]);
    let mut ruvi = Ruvi::new();
    let (view, opened) = open(dir.path(), &mut ruvi, None).await;
    assert!(text(&opened, 0).starts_with("Default"));
    assert_eq!(cursor(&opened), Some(0));
    // Lines: the four roles.
    assert_eq!(opened["selectable"], json!([0, 1, 2, 3]));

    // Team agents is the fourth line (Default, Chats, Orchestrator, Team agents).
    assert_eq!(view.key(&ruvi.host, &press(CHOOSE, 3)), None);
    let listed = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(text(&listed, 0), "Model of: Team agents");
    // Team has no own choice, so initial cursor lands on "Use the default".
    assert_eq!(cursor(&listed), Some(2));
    // Lines: title, blank, default, agent, opus.
    let can = listed["selectable"].as_array().unwrap();
    assert!(!can.contains(&json!(0)) && !can.contains(&json!(1)));
    assert!(can.contains(&json!(4)));
    let asks = view.key(&ruvi.host, &press(CHOOSE, 4));
    let opus = Choice {
        agent: "claude".to_owned(),
        model: Some("opus".to_owned()),
    };
    assert_eq!(asks, Some(Asked::Set(Role::Team, Some(opus.clone()))));

    let socket = dir.path().join("daemon.sock");
    let (setting, host) = (view.clone(), ruvi.host.clone());
    let set = tokio::spawn(async move {
        setting
            .set(&host, &socket.into(), Role::Team, Some(opus))
            .await;
    });
    let roles = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    set.await.unwrap();
    assert!(text(&roles, 0).starts_with("Default"));
    assert_eq!(*asked.lock().unwrap(), ["model/list", "model/set"]);
    // Backspace drops a role's own choice.
    assert_eq!(
        view.key(&ruvi.host, &press(BACK, 3)),
        Some(Asked::Set(Role::Team, None))
    );
}

/// From a chat: its own models first, `<Tab>` goes through the roles, and a
/// choice closes the window.
#[tokio::test]
async fn the_chat_window_changes_the_chat_or_a_role() {
    let dir = tempfile::tempdir().unwrap();
    fake(dir.path(), &[("model/list", list())]);
    let mut ruvi = Ruvi::new();
    let chat = For {
        who: Who::Chat(3),
        now: Some(Choice {
            agent: "claude".to_owned(),
            model: Some("sonnet".to_owned()),
        }),
    };
    let (view, opened) = open(dir.path(), &mut ruvi, Some(chat)).await;
    assert!(text(&opened, 0).starts_with("[This chat]"));
    // Active choice "sonnet" is at line 4 (tabs, blank, claude, opus, sonnet).
    assert_eq!(cursor(&opened), Some(4));

    assert_eq!(view.key(&ruvi.host, &press(NEXT, 0)), None);
    let orch_tab = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert!(text(&orch_tab, 0).contains("[Orchestrator]"));
    assert_eq!(cursor(&orch_tab), Some(2));

    assert_eq!(view.key(&ruvi.host, &press(NEXT, 0)), None);
    let next = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert!(text(&next, 0).contains("[Team agents]"));
    assert_eq!(cursor(&next), Some(2));

    assert_eq!(view.key(&ruvi.host, &press(NEXT, 0)), None);
    let default_tab = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert!(text(&default_tab, 0).contains("[Default]"));
    // Default choice is claude/sonnet -> line 4.
    assert_eq!(cursor(&default_tab), Some(4));

    assert_eq!(view.key(&ruvi.host, &press(NEXT, 0)), None);
    let back_to_chat = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert!(text(&back_to_chat, 0).starts_with("[This chat]"));
    assert_eq!(cursor(&back_to_chat), Some(4));

    // Back on this chat: title, blank, agent, opus.
    let asks = view.key(&ruvi.host, &press(CHOOSE, 3));
    let to = Choice {
        agent: "claude".to_owned(),
        model: Some("opus".to_owned()),
    };
    assert_eq!(
        asks,
        Some(Asked::Change {
            who: Who::Chat(3),
            to
        })
    );
    ruvi.take(host_methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(view.key(&ruvi.host, &press(CHOOSE, 3)), None);
}

/// When no active choice matches, cursor lands on the first selectable row so
/// `<CR>` works on the first keystroke.
#[tokio::test]
async fn initial_cursor_falls_back_to_first_selectable_row() {
    let dir = tempfile::tempdir().unwrap();
    let unchosen = json!({
        "agents": [{ "id": "claude", "models": ["opus", "sonnet"] }],
    });
    fake(dir.path(), &[("model/list", unchosen)]);
    let mut ruvi = Ruvi::new();
    let chat = For {
        who: Who::Chat(9),
        now: None,
    };
    let (view, opened) = open(dir.path(), &mut ruvi, Some(chat)).await;
    // Tabs (0), blank (1), claude (2), opus (3).
    let start = cursor(&opened).unwrap();
    assert_eq!(start, 3);
    let asks = view.key(&ruvi.host, &press(CHOOSE, start));
    assert_eq!(
        asks,
        Some(Asked::Change {
            who: Who::Chat(9),
            to: Choice {
                agent: "claude".to_owned(),
                model: Some("opus".to_owned()),
            },
        })
    );
    ruvi.take(host_methods::UI_CLOSE, &Value::Null).await;
}

/// Cold open fetches cached state (`ask: false`), opens immediately with a
/// loading indicator, and refreshes in place once background `ask: true`
/// completes while keeping the user's current role/tab selection.
#[tokio::test]
async fn cold_open_shows_cached_state_and_refreshes_in_background() {
    let dir = tempfile::tempdir().unwrap();
    let (ask_tx, ask_rx) = std_mpsc::channel::<()>();
    let (gate_tx, gate_rx) = std_mpsc::channel::<()>();
    let gate_rx = Arc::new(Mutex::new(gate_rx));
    let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
    let seen = Arc::clone(&requests);

    serve(dir.path().join("daemon.sock"), move |req| {
        seen.lock().unwrap().push(req.clone());
        let ask_flag = req["params"]["ask"].as_bool() == Some(true);
        if ask_flag {
            let _ = ask_tx.send(());
            let _ = gate_rx.lock().unwrap().recv();
            Some(json!({ "id": req["id"], "result": list() }))
        } else {
            Some(json!({ "id": req["id"], "result": cold_list() }))
        }
    });

    let mut ruvi = Ruvi::new();
    let (view, opened) = open(dir.path(), &mut ruvi, None).await;
    assert!(all_text(&opened).contains("Checking agents for available models..."));
    // First call must not block on `ask: true`.
    {
        let reqs = requests.lock().unwrap();
        assert_eq!(reqs[0]["method"], "model/list");
        assert_eq!(reqs[0]["params"]["ask"], false);
    }

    // Drill into Default role while background probe is still running.
    assert_eq!(view.key(&ruvi.host, &press(CHOOSE, 0)), None);
    let drilling = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(text(&drilling, 0), "Model of: Default");
    assert!(all_text(&drilling).contains("Checking available models..."));

    // Wait for background `ask: true` request, then release it.
    ask_rx.recv().unwrap();
    gate_tx.send(()).unwrap();

    let refreshed = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(refreshed["view"], VIEW);
    // Preserves the user's current role selection and removes loading text.
    assert_eq!(text(&refreshed, 0), "Model of: Default");
    let body = all_text(&refreshed);
    assert!(body.contains("opus"), "{body}");
    assert!(body.contains("sonnet  now"), "{body}");
    assert!(!body.contains("Checking available models..."), "{body}");
    assert_eq!(cursor(&refreshed), Some(4));
}

#[tokio::test]
async fn showing_twice_reuses_the_existing_float() {
    let dir = tempfile::tempdir().unwrap();
    fake(dir.path(), &[("model/list", list())]);
    let mut ruvi = Ruvi::new();
    let (view, _) = open(dir.path(), &mut ruvi, None).await;

    let (shown, host) = (view.clone(), ruvi.host.clone());
    let socket = dir.path().join("daemon.sock").into();
    let second = tokio::spawn(async move {
        shown.show(&host, socket, KeysConfig::default(), None).await;
    });
    let updated = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(updated["view"], VIEW);
    second.await.unwrap();
}

/// The roles stay on their lines when the answer comes, so the cursor stays
/// where the user moved it. An agent that couldn't be asked is told.
#[tokio::test]
async fn a_refresh_leaves_the_cursor_and_tells_a_problem() {
    let dir = tempfile::tempdir().unwrap();
    serve(dir.path().join("daemon.sock"), move |req| {
        if req["params"]["ask"].as_bool() == Some(true) {
            let error = json!({ "code": -1, "message": "no answer" });
            Some(json!({ "id": req["id"], "error": error }))
        } else {
            Some(json!({ "id": req["id"], "result": cold_list() }))
        }
    });
    let mut ruvi = Ruvi::new();
    open(dir.path(), &mut ruvi, None).await;
    let refreshed = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(cursor(&refreshed), None);
    let told = ruvi.take(host_methods::UI_NOTIFY, &Value::Null).await;
    assert!(told["message"].as_str().unwrap().contains("no answer"));
}

/// Closing the float ignores late background probe results and never sends
/// `UI_UPDATE` for the closed `ViewId`.
#[tokio::test]
async fn closing_float_ignores_late_background_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let (ask_tx, ask_rx) = std_mpsc::channel::<()>();
    let (gate_tx, gate_rx) = std_mpsc::channel::<()>();
    let (done_tx, done_rx) = std_mpsc::channel::<()>();
    let gate_rx = Arc::new(Mutex::new(gate_rx));

    serve(dir.path().join("daemon.sock"), move |req| {
        if req["params"]["ask"].as_bool() == Some(true) {
            let _ = ask_tx.send(());
            let _ = gate_rx.lock().unwrap().recv();
            let _ = done_tx.send(());
            Some(json!({ "id": req["id"], "result": list() }))
        } else {
            Some(json!({ "id": req["id"], "result": cold_list() }))
        }
    });

    let mut ruvi = Ruvi::new();
    let (view, _opened) = open(dir.path(), &mut ruvi, None).await;
    ask_rx.recv().unwrap();

    // Close the window before background probe returns.
    view.closed(&json!({ "view": VIEW }));
    gate_tx.send(()).unwrap();
    done_rx.recv().unwrap();

    // Let the background task finish running after receiving the daemon reply.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(ruvi.is_quiet());
}
