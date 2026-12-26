//! The list of saved chats against a real daemon.

use super::*;
use crate::test_daemon::{Daemon, Ruvi};
use ruvi_plugin_sdk::protocol::methods as host_methods;

const VIEW: u64 = 5;

fn source(daemon: &Daemon) -> Source {
    Source {
        root: daemon.root(),
        socket: daemon.socket(),
        delete_key: "d".to_owned(),
    }
}

fn text(line: &Value) -> String {
    let spans = line.as_array().unwrap().iter();
    spans.map(|s| s["text"].as_str().unwrap()).collect()
}

fn texts(view: &Value) -> Vec<String> {
    view["lines"].as_array().unwrap().iter().map(text).collect()
}

fn press(action: &str, line: usize) -> Value {
    json!({ "view": VIEW, "action": action, "line": line })
}

#[test]
fn an_age_is_in_the_largest_unit_that_fits() {
    let now = 10_000_000;
    let told = |ago| age(now - ago, now);
    assert_eq!(told(59), "just now");
    assert_eq!(told(60), "1 min ago");
    assert_eq!(told(59 * 60 + 59), "59 min ago");
    assert_eq!(told(3600), "1 h ago");
    assert_eq!(told(24 * 3600 - 1), "23 h ago");
    assert_eq!(told(29 * 24 * 3600), "29 d ago");
    // A clock that went back.
    assert_eq!(age(now + 5, now), "just now");
}

/// The parts stand in columns, and a title stays on its line.
#[test]
fn a_line_says_which_chat_it_is() {
    let chat = |id: &str, title: Option<&str>, running| Saved {
        id: id.to_owned(),
        title: title.map(str::to_owned),
        last_used: 0,
        running,
    };
    let chats = [
        chat("claude-10", Some("Fix\nthe \u{1b}[31mbug"), true),
        chat("b-1", None, false),
    ];
    let lines = json!({ "lines": lines(&chats, 7200) });
    assert_eq!(
        texts(&lines),
        [
            "claude-10  running  Fix the [31mbug",
            "b-1        2 h ago  no message yet"
        ]
    );
}

/// The one used last comes first, one key deletes, and the last one
/// deleted closes the window.
#[tokio::test]
async fn a_key_deletes_the_chat_under_the_cursor() {
    let (daemon, mut ruvi) = (Daemon::new(), Ruvi::new());
    daemon.chat("claude-1", "Old", 7200);
    daemon.chat("claude-2", "New", 120);
    let (view, host) = (ChatsView::default(), ruvi.host.clone());
    let (shown, source) = (view.clone(), source(&daemon));
    let opening = tokio::spawn(async move { shown.show(&host, source).await });
    let open = ruvi.take(methods::UI_OPEN, &json!({ "view": VIEW })).await;
    opening.await.unwrap();
    assert_eq!(
        texts(&open),
        ["claude-2  2 min ago  New", "claude-1  2 h ago    Old"]
    );
    assert_eq!(open["keys"][1]["key"], "d");

    assert_eq!(view.key(&ruvi.host, &press(DELETE, 0)), None);
    // The second `d` of a `dd`, and a key that the lines moved under.
    assert_eq!(view.key(&ruvi.host, &press(DELETE, 1)), None);
    assert_eq!(view.key(&ruvi.host, &press(OPEN, 1)), None);
    let update = ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(texts(&update), ["claude-1  2 h ago  Old"]);
    tokio::time::sleep(DELETE_PAUSE * 2).await;
    assert!(ruvi.is_quiet());

    assert_eq!(view.key(&ruvi.host, &press(DELETE, 0)), None);
    let closed = ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(closed["view"], VIEW);
    let host = ruvi.host.clone();
    let source = self::source(&daemon);
    let empty = tokio::spawn(async move { ChatsView::default().show(&host, source).await });
    let told = ruvi.take(host_methods::UI_NOTIFY, &Value::Null).await;
    empty.await.unwrap();
    assert_eq!(told["message"], NONE);
}

/// `<CR>` names the chat and closes the window.
#[tokio::test]
async fn enter_goes_on_with_the_chat_under_the_cursor() {
    let (daemon, mut ruvi) = (Daemon::new(), Ruvi::new());
    daemon.chat("claude-1", "Old", 7200);
    let (view, host) = (ChatsView::default(), ruvi.host.clone());
    let (shown, source) = (view.clone(), source(&daemon));
    let opening = tokio::spawn(async move { shown.show(&host, source).await });
    ruvi.take(methods::UI_OPEN, &json!({ "view": VIEW })).await;
    opening.await.unwrap();
    assert_eq!(view.key(&ruvi.host, &press(OPEN, 7)), None);
    let id = view.key(&ruvi.host, &press(OPEN, 0));
    assert_eq!(id.as_deref(), Some("claude-1"));
    ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(view.key(&ruvi.host, &press(OPEN, 0)), None);
}
