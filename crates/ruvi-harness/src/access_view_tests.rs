//! The window of a request against a fake Ruvi and a fake daemon.

use std::path::Path;

use tokio::task::JoinHandle;

use super::*;
use crate::access_rows::tests::{access, changed};
use crate::test_daemon::{Ruvi, fake_calls};

const VIEW: u64 = 5;
const COMMAND: &str = "./gen.sh --all";

fn allowed(always: bool) -> Allowed {
    Allowed {
        command: COMMAND.to_owned(),
        seen: "abc".to_owned(),
        always,
    }
}

type Asked = Arc<Mutex<Vec<Value>>>;

fn daemon(dir: &Path, takes_it: bool) -> Asked {
    let checked = json!({ "command": COMMAND, "seen": "abc", "changes": [] });
    let answers = [("access/check", checked), ("access/answer", json!({}))];
    fake_calls(dir, &answers[..=usize::from(takes_it)])
}

fn answers(asked: &Asked) -> Vec<Value> {
    let asked = asked.lock().unwrap();
    let its = asked
        .iter()
        .filter(|call| call["method"] == "access/answer");
    its.map(|call| call["params"].clone()).collect()
}

async fn open(dir: &Path, ruvi: &mut Ruvi) -> (AccessView, JoinHandle<Answer>) {
    open_that(dir, ruvi, Sends::Now).await
}

async fn open_that(dir: &Path, ruvi: &mut Ruvi, sends: Sends) -> (AccessView, JoinHandle<Answer>) {
    let view = AccessView::default();
    let (shown, host, socket) = (view.clone(), ruvi.host.clone(), dir.join("daemon.sock"));
    let asking =
        tokio::spawn(async move { shown.ask(&host, socket.into(), access(), sends).await });
    let opened = ruvi.take(methods::UI_OPEN, &json!({ "view": VIEW })).await;
    assert_eq!(opened["field"]["label"], LABEL);
    while view.lock().is_none() {
        tokio::task::yield_now().await;
    }
    (view, asking)
}

fn key(action: &str, line: usize) -> Value {
    json!({ "view": VIEW, "action": action, "line": line })
}

/// Writes the command, and returns the page that asks to allow it.
async fn write(view: &AccessView, ruvi: &mut Ruvi) -> Value {
    let text = json!({ "view": VIEW, "text": COMMAND });
    assert!(view.submitted(&ruvi.host, &text));
    let busy = ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(busy.get("field"), None);
    assert_eq!(busy["keys"], json!([]));
    ruvi.take(methods::UI_UPDATE, &Value::Null).await
}

#[tokio::test]
async fn the_daemon_gets_what_the_user_wrote_and_read() {
    let dir = tempfile::tempdir().unwrap();
    let asked = daemon(dir.path(), true);
    let mut ruvi = Ruvi::new();
    let (view, asking) = open(dir.path(), &mut ruvi).await;
    let page = write(&view, &mut ruvi).await;
    assert_eq!(page.get("field"), None);
    assert_eq!(answers(&asked).len(), 0, "nothing is allowed yet");

    assert!(view.key(&ruvi.host, &key("always", 0)));
    // A second key does nothing.
    assert!(view.key(&ruvi.host, &key("once", 0)));
    ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(asking.await.unwrap(), Answer::Allowed(allowed(true)));
    let allow = json!({ "command": COMMAND, "seen": "abc", "always": true });
    let told = json!({
        "repoPath": "/p", "id": "claude-1", "request": "request-1", "allow": allow
    });
    assert_eq!(answers(&asked), [told]);
}

/// A key of the first page that arrives late allows nothing.
#[tokio::test]
async fn a_key_of_another_page_chooses_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let asked = daemon(dir.path(), true);
    let mut ruvi = Ruvi::new();
    let (view, _asking) = open(dir.path(), &mut ruvi).await;
    view.key(&ruvi.host, &key("once", 0));
    view.key(&ruvi.host, &key(ON_ALLOW, 7));
    let page = write(&view, &mut ruvi).await;
    let lines = page["lines"].as_array().unwrap().len();
    for line in 0..lines {
        assert!(view.key(&ruvi.host, &key(ON_WRITE, line)));
    }
    assert!(matches!(view.lock().as_ref().unwrap().page, Page::Allow(_)));
    assert!(!view.key(&ruvi.host, &json!({ "view": 9, "action": "once" })));
    assert_eq!(answers(&asked), [] as [Value; 0]);
}

#[tokio::test]
async fn an_answer_that_the_daemon_refused_asks_again() {
    let dir = tempfile::tempdir().unwrap();
    daemon(dir.path(), false);
    let mut ruvi = Ruvi::new();
    let (view, asking) = open(dir.path(), &mut ruvi).await;
    write(&view, &mut ruvi).await;
    view.key(&ruvi.host, &key("once", 0));
    ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    let page = ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(page["field"]["label"], LABEL);
    assert!(page["lines"].to_string().contains(COMMAND));

    // Closing it is no answer.
    view.closed(&json!({ "view": VIEW }));
    assert_eq!(asking.await.unwrap(), Answer::Back);
}

#[tokio::test]
async fn denying_sends_a_no() {
    let dir = tempfile::tempdir().unwrap();
    let asked = daemon(dir.path(), true);
    let mut ruvi = Ruvi::new();
    let (view, asking) = open(dir.path(), &mut ruvi).await;
    let line = view.lock().as_ref().unwrap().screen().cursor.unwrap();
    view.key(&ruvi.host, &key(ON_WRITE, line));
    ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(asking.await.unwrap(), Answer::Denied);
    assert_eq!(answers(&asked)[0]["allow"], Value::Null);
}

/// Opens the window of a command that changed, on the page of the change.
async fn open_changed(dir: &Path, ruvi: &mut Ruvi) -> (AccessView, JoinHandle<Answer>, Value) {
    let view = AccessView::default();
    let (shown, host, socket) = (view.clone(), ruvi.host.clone(), dir.join("daemon.sock"));
    let asking =
        tokio::spawn(async move { shown.ask(&host, socket.into(), changed(), Sends::Now).await });
    let opened = ruvi.take(methods::UI_OPEN, &json!({ "view": VIEW })).await;
    assert_eq!(opened.get("field"), None, "there is nothing to write");
    assert_eq!(opened["keys"], json!([]));
    let page = ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    (view, asking, page)
}

#[tokio::test]
async fn a_command_that_changed_is_shown_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let change = json!({
        "path": "gen.sh", "was": "file", "now": "file", "lines": [{ "added": "planted" }]
    });
    let checked = json!({ "command": COMMAND, "seen": "abc", "changes": [change] });
    let said = [("access/changed", checked), ("access/answer", json!({}))];
    let asked = fake_calls(dir.path(), &said);
    let mut ruvi = Ruvi::new();
    let (view, asking, page) = open_changed(dir.path(), &mut ruvi).await;
    assert!(page["lines"].to_string().contains("+planted"));
    // Where the cursor starts, <CR> only reads.
    let line = usize::try_from(page["cursor"].as_u64().unwrap()).unwrap();
    assert!(view.key(&ruvi.host, &key(ON_ALLOW, line)));
    assert_eq!(answers(&asked).len(), 0);
    view.key(&ruvi.host, &key("always", line));
    ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(asking.await.unwrap(), Answer::Allowed(allowed(true)));
    let allow = json!({ "command": COMMAND, "seen": "abc", "always": true });
    assert_eq!(answers(&asked)[0]["allow"], allow);
}

#[tokio::test]
async fn a_change_that_cant_be_shown_can_only_be_denied() {
    let dir = tempfile::tempdir().unwrap();
    let asked = fake_calls(dir.path(), &[("access/answer", json!({}))]);
    let mut ruvi = Ruvi::new();
    let (view, asking, page) = open_changed(dir.path(), &mut ruvi).await;
    assert!(page["lines"].to_string().contains("Not allowed: "));
    for yes in ["once", "always"] {
        view.key(&ruvi.host, &key(yes, 0));
    }
    let again = view.lock().as_ref().unwrap().screen().cursor.unwrap();
    view.key(&ruvi.host, &key(ON_STOPPED, again));
    for _ in 0..2 {
        ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    }
    view.key(&ruvi.host, &key(ON_STOPPED, again + 1));
    ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(asking.await.unwrap(), Answer::Denied);
    assert_eq!(answers(&asked)[0]["allow"], Value::Null);
}

#[tokio::test]
async fn concurrent_ask_closes_displaced_float_and_resolves_prior_to_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut ruvi = Ruvi::new();
    let view = AccessView::default();

    let (v1, h1, s1) = (
        view.clone(),
        ruvi.host.clone(),
        dir.path().join("daemon.sock"),
    );
    let t1 = tokio::spawn(async move { v1.ask(&h1, s1.into(), access(), Sends::Now).await });
    let (v2, h2, s2) = (
        view.clone(),
        ruvi.host.clone(),
        dir.path().join("daemon.sock"),
    );
    let t2 = tokio::spawn(async move { v2.ask(&h2, s2.into(), access(), Sends::Now).await });

    let c1 = ruvi.call().await;
    let c2 = ruvi.call().await;
    assert_eq!(c1["method"], methods::UI_OPEN);
    assert_eq!(c2["method"], methods::UI_OPEN);

    ruvi.host
        .complete(&json!({ "id": c1["id"], "result": { "view": 10 } }));
    ruvi.host
        .complete(&json!({ "id": c2["id"], "result": { "view": 11 } }));

    let closed = ruvi.take(methods::UI_CLOSE, &Value::Null).await;
    let closed_view = closed["view"].as_u64().unwrap();
    assert!(closed_view == 10 || closed_view == 11, "{closed}");
    let active_view = view.lock().as_ref().unwrap().view;
    assert_ne!(active_view, closed_view);

    view.closed(&json!({ "view": active_view }));
    assert_eq!(t1.await.unwrap(), Answer::Back);
    assert_eq!(t2.await.unwrap(), Answer::Back);
}

/// Whoever opened the window sends what was chosen in it.
#[tokio::test]
async fn an_answer_for_later_is_told_to_nobody() {
    let dir = tempfile::tempdir().unwrap();
    let asked = daemon(dir.path(), true);
    for (action, answer) in [
        ("once", Answer::Allowed(allowed(false))),
        ("deny", Answer::Denied),
    ] {
        let mut ruvi = Ruvi::new();
        let (view, asking) = open_that(dir.path(), &mut ruvi, Sends::Later).await;
        write(&view, &mut ruvi).await;
        view.key(&ruvi.host, &key(action, 0));
        ruvi.take(methods::UI_UPDATE, &Value::Null).await;
        ruvi.take(methods::UI_CLOSE, &Value::Null).await;
        assert_eq!(asking.await.unwrap(), answer);
    }
    assert_eq!(answers(&asked), [] as [Value; 0]);
}
