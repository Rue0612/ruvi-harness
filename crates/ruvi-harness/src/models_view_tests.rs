//! The window of AI models against a fake daemon.

use super::*;
use crate::test_daemon::{Ruvi, fake};
use ruvi_plugin_sdk::protocol::methods as host_methods;

const VIEW: u64 = 5;

fn list() -> Value {
    json!({
        "default": { "agent": "claude", "model": "sonnet" },
        "agents": [{ "id": "claude", "models": ["opus", "sonnet"] }],
    })
}

fn press(action: &str, line: usize) -> Value {
    json!({ "view": VIEW, "action": action, "line": line })
}

fn text(view: &Value, line: usize) -> String {
    let spans = view["lines"][line].as_array().unwrap().iter();
    spans.map(|s| s["text"].as_str().unwrap()).collect()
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
    // Lines: the four roles.
    assert_eq!(opened["selectable"], json!([0, 1, 2, 3]));

    // Team agents is the fourth line.
    assert_eq!(view.key(&ruvi.host, &press(CHOOSE, 3)), None);
    let listed = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(text(&listed, 0), "Model of: Team agents");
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

    assert_eq!(view.key(&ruvi.host, &press(NEXT, 0)), None);
    let next = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert!(text(&next, 0).contains("[Orchestrator]"));

    for _ in 0..3 {
        view.key(&ruvi.host, &press(NEXT, 0));
        ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    }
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
