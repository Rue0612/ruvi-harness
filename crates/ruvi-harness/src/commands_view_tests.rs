//! The list of allowed commands against a fake Ruvi and a fake daemon.

use std::path::Path;

use super::*;
use crate::test_daemon::{Ruvi, fake_calls};

const VIEW: u64 = 5;

type Asked = Arc<Mutex<Vec<Value>>>;

fn list(commands: &[&str]) -> Value {
    let one = |command: &&str| json!({ "command": command, "since": now() });
    json!({ "commands": commands.iter().map(one).collect::<Vec<_>>() })
}

/// What the daemon was asked for, without the first list.
fn asked(asked: &Asked) -> Vec<(String, String)> {
    let asked = asked.lock().unwrap();
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    let calls = asked.iter().skip(1);
    calls
        .map(|call| (text(&call["method"]), text(&call["params"]["command"])))
        .collect()
}

async fn open(dir: &Path, ruvi: &mut Ruvi) -> (CommandsView, Value) {
    let view = CommandsView::default();
    let (shown, host, socket) = (view.clone(), ruvi.host.clone(), dir.join("daemon.sock"));
    let keys = KeysConfig::default();
    tokio::spawn(async move { shown.show(&host, socket.into(), "/p".into(), keys).await });
    let opened = ruvi.take(methods::UI_OPEN, &json!({ "view": VIEW })).await;
    while view.lock().is_none() {
        tokio::task::yield_now().await;
    }
    (view, opened)
}

/// Waits until the window takes keys again.
async fn drawn(view: &CommandsView, ruvi: &mut Ruvi) -> Value {
    let page = ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    while view.lock().as_ref().unwrap().busy {
        tokio::task::yield_now().await;
    }
    page
}

fn key(action: &str, line: usize) -> Value {
    json!({ "view": VIEW, "action": action, "line": line })
}

fn has(page: &Value, text: &str) -> bool {
    page["lines"].to_string().contains(text)
}

fn has_key(page: &Value, action: &str) -> bool {
    page["keys"]
        .as_array()
        .is_some_and(|keys| keys.iter().any(|k| k["action"] == action))
}

#[tokio::test]
async fn the_command_under_the_cursor_is_removed_only_after_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let answers = [
        ("access/list", list(&["./gen.sh", "typos docs"])),
        ("access/remove", list(&["./gen.sh"])),
    ];
    let calls = fake_calls(dir.path(), &answers);
    let mut ruvi = Ruvi::new();
    let (view, opened) = open(dir.path(), &mut ruvi).await;
    assert!(has_key(&opened, REMOVE));
    let rows: Vec<u64> = serde_json::from_value(opened["selectable"].clone()).unwrap();
    assert_eq!(rows.len(), 2, "only the commands take the cursor");
    let last = usize::try_from(rows[1]).unwrap();
    assert!(view.key(&ruvi.host, &key(REMOVE, 0)), "a note");
    assert!(view.key(&ruvi.host, &key(REMOVE, last)));
    // Ruvi still shows the old lines, so a second key would hit another one.
    assert!(view.key(&ruvi.host, &key(REMOVE, last - 1)));
    let asked_cancel = ruvi.take(methods::UI_CONFIRM, &json!({})).await;
    assert_eq!(asked_cancel["kind"], "caution");
    assert_eq!(asked_cancel["defaultId"], KEEP);
    assert_eq!(asked_cancel["cancelId"], KEEP);
    assert!(asked_cancel["approveId"].is_null());
    assert!(
        asked_cancel["message"]
            .as_str()
            .unwrap()
            .contains("typos docs")
    );
    assert_eq!(asked_cancel["choices"][1]["id"], REMOVE);
    assert!(asked_cancel["choices"][1]["shortcut"].is_null());
    drawn(&view, &mut ruvi).await;
    assert!(asked(&calls).is_empty(), "no answer keeps the command");

    assert!(view.key(&ruvi.host, &key(REMOVE, last)));
    ruvi.take(methods::UI_CONFIRM, &json!({ "choice": REMOVE }))
        .await;
    let page = drawn(&view, &mut ruvi).await;
    assert!(!has(&page, "typos"));
    let removed = ("access/remove".to_owned(), "typos docs".to_owned());
    assert_eq!(asked(&calls), [removed]);
}

#[tokio::test]
async fn the_user_adds_a_command_in_the_field() {
    let dir = tempfile::tempdir().unwrap();
    let answers = [("access/list", list(&[])), ("access/add", list(&["make"]))];
    let calls = fake_calls(dir.path(), &answers);
    let mut ruvi = Ruvi::new();
    let (view, opened) = open(dir.path(), &mut ruvi).await;
    assert!(has(&opened, NONE_YET));
    assert!(has_key(&opened, ADD));
    assert!(!has_key(&opened, REMOVE), "empty list hides remove");
    let text = json!({ "view": VIEW, "text": "make" });
    assert!(view.submitted(&ruvi.host, &text), "no field yet");
    view.key(&ruvi.host, &key(ADD, 0));
    let page = drawn(&view, &mut ruvi).await;
    assert_eq!(page["field"]["label"], LABEL);
    view.submitted(&ruvi.host, &text);
    let page = drawn(&view, &mut ruvi).await;
    assert_eq!(page.get("field"), None);
    assert!(has(&page, "make"));
    assert!(has_key(&page, REMOVE));
    assert_eq!(
        asked(&calls),
        [("access/add".to_owned(), "make".to_owned())]
    );
}

#[tokio::test]
async fn reopening_commands_while_open_updates_the_existing_float() {
    let dir = tempfile::tempdir().unwrap();
    fake_calls(dir.path(), &[("access/list", list(&["make"]))]);
    let mut ruvi = Ruvi::new();
    let (view, _) = open(dir.path(), &mut ruvi).await;
    let (shown, host, socket) = (
        view.clone(),
        ruvi.host.clone(),
        dir.path().join("daemon.sock"),
    );
    tokio::spawn(async move {
        shown
            .show(&host, socket.into(), "/p".into(), KeysConfig::default())
            .await;
    });
    let updated = ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(updated["view"], VIEW);
    assert_eq!(updated["title"], TITLE);
    assert_eq!(view.lock().as_ref().unwrap().view, VIEW);
}

#[tokio::test]
async fn a_command_that_cant_be_allowed_says_why() {
    let dir = tempfile::tempdir().unwrap();
    fake_calls(dir.path(), &[("access/list", list(&["make"]))]);
    let mut ruvi = Ruvi::new();
    let (view, _) = open(dir.path(), &mut ruvi).await;
    view.key(&ruvi.host, &key(ADD, 0));
    drawn(&view, &mut ruvi).await;
    let text = json!({ "view": VIEW, "text": "a | b" });
    view.submitted(&ruvi.host, &text);
    let page = drawn(&view, &mut ruvi).await;
    assert!(has(&page, "Not allowed: ") && has(&page, "You wrote: a | b"));
    view.key(&ruvi.host, &key(BACK, 0));
    assert!(has(&drawn(&view, &mut ruvi).await, "make"));

    assert!(!view.key(&ruvi.host, &json!({ "view": 9, "action": ADD })));
    assert!(!view.closed(&json!({ "view": 9 })));
    assert!(view.closed(&json!({ "view": VIEW })));
    assert!(!view.submitted(&ruvi.host, &text));
}

/// Agents run the whole text, so the user sees the whole text.
#[test]
fn a_long_command_is_not_cut() {
    let long = "./gen.sh ".repeat(20);
    let open = Open {
        view: VIEW,
        cols: Some(40),
        socket: PathBuf::from("/none").into(),
        root: "/p".into(),
        keys: KeysConfig::default(),
        commands: vec![Allowed {
            command: long.clone(),
            since: now(),
        }],
        page: Page::List,
        busy: false,
    };
    let (lines, _) = open.lines();
    assert!(lines.iter().any(|(line, _)| line[0].text == long));
}

#[tokio::test]
async fn showing_twice_reuses_the_existing_float() {
    let dir = tempfile::tempdir().unwrap();
    let answers = [
        ("access/list", list(&["./gen.sh"])),
        ("access/list", list(&["make"])),
    ];
    fake_calls(dir.path(), &answers);
    let mut ruvi = Ruvi::new();
    let (view, _) = open(dir.path(), &mut ruvi).await;

    let (shown, host, socket) = (
        view.clone(),
        ruvi.host.clone(),
        dir.path().join("daemon.sock"),
    );
    let keys = KeysConfig::default();
    let reopen =
        tokio::spawn(async move { shown.show(&host, socket.into(), "/p".into(), keys).await });
    let updated = ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(updated["view"], VIEW);
    assert!(has(&updated, "make"));
    reopen.await.unwrap();
    assert_eq!(view.lock().as_ref().unwrap().view, VIEW);
}
