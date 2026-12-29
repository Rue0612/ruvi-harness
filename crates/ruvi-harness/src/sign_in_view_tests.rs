//! The window of sign-ins against a fake daemon and a fake Ruvi.

use std::path::Path;

use super::*;
use crate::test_daemon::{Ruvi, serve};
use ruvi_plugin_sdk::protocol::methods as host_methods;

const VIEW: u64 = 5;
const PAGE: &str = "https://claude.com/authorize?code=true";

/// A daemon where signing in shows a page and then has an account.
fn daemon(dir: &Path) -> Arc<Mutex<Vec<String>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    serve(dir.join("daemon.sock"), move |request| {
        let method = request["method"].as_str().unwrap();
        seen.lock().unwrap().push(method.to_owned());
        let result = match method {
            "sign_in/list" => json!({ "signIns": [{
                "agent": "claude", "name": "Claude", "program": "Claude Code",
                "account": null, "problem": null, "missing": null, "keptIn": "/data/kept",
                "pasteCode": true,
            }] }),
            "sign_in/start" => {
                json!({ "account": { "name": "me", "plan": "max", "endsAt": null } })
            }
            _ => json!({ "account": null }),
        };
        let answer = json!({ "id": request["id"], "result": result });
        let note = json!({ "method": SIGN_IN_OPEN, "params": { "url": PAGE } });
        Some(match method {
            "sign_in/start" => json!([note, answer]),
            _ => json!([answer]),
        })
    });
    asked
}

fn press(line: usize) -> Value {
    json!({ "view": VIEW, "action": CHOOSE, "line": line })
}

fn text(view: &Value) -> String {
    let lines = view["lines"].as_array().unwrap().iter();
    let line = |line: &Value| -> String {
        let spans = line.as_array().unwrap().iter();
        spans.map(|s| s["text"].as_str().unwrap()).collect()
    };
    lines.map(line).collect::<Vec<_>>().join("\n")
}

async fn open(dir: &Path, ruvi: &mut Ruvi) -> (SignInView, usize) {
    let view = SignInView::default();
    let (shown, host, socket) = (view.clone(), ruvi.host.clone(), dir.join("daemon.sock"));
    let opening = tokio::spawn(async move { shown.show(&host, socket.into(), None).await });
    let opened = ruvi
        .take(host_methods::UI_OPEN, &json!({ "view": VIEW }))
        .await;
    assert_eq!(opened["title"], "Set up Claude for the agents");
    opening.await.unwrap();
    let start = opened["cursor"].as_u64().unwrap();
    (view, usize::try_from(start).unwrap())
}

/// `<CR>` starts it, Ruvi is asked to open the page, and the account shows.
#[tokio::test]
async fn signing_in_opens_the_page_and_then_shows_the_account() {
    let dir = tempfile::tempdir().unwrap();
    daemon(dir.path());
    let mut ruvi = Ruvi::new();
    let (view, start) = open(dir.path(), &mut ruvi).await;

    // The cursor starts on the first choice.
    let row = view.key(&press(start)).unwrap();
    assert_eq!(row, Row::Start(0));
    let (taking, host) = (view.clone(), ruvi.host.clone());
    let taken = tokio::spawn(async move { taking.take(&host, row).await });
    let mut last = Value::Null;
    while !text_of(&last).contains("Claude Max") {
        let (method, params) = ruvi.next(&json!({ "opened": true })).await;
        if method == host_methods::BROWSER_OPEN {
            assert_eq!(params["url"], PAGE);
        } else {
            last = params;
        }
    }
    assert!(taken.await.unwrap(), "the home shows the new account");
    assert_eq!(
        view.key(&json!({ "view": 9, "action": CHOOSE, "line": 0 })),
        None
    );
    // On an account, a line of text does nothing.
    assert_eq!(view.key(&press(1)), Some(Row::Text));
}

fn text_of(update: &Value) -> String {
    if update.is_null() {
        String::new()
    } else {
        text(update)
    }
}

#[tokio::test]
async fn closing_the_window_cancels_a_sign_in_that_waits() {
    let dir = tempfile::tempdir().unwrap();
    let asked = daemon(dir.path());
    let mut ruvi = Ruvi::new();
    let (view, _) = open(dir.path(), &mut ruvi).await;
    view.lock().as_mut().unwrap().page = Page::Waiting(0, Browser::Opened);
    view.closed(&json!({ "view": VIEW }));
    let cancelled = || asked.lock().unwrap().iter().any(|m| m == "sign_in/cancel");
    while !cancelled() {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert!(view.lock().is_none());
}

/// Without the permission, the user gets the line to add and the address.
#[tokio::test]
async fn a_page_that_can_not_open_is_shown_with_why() {
    let dir = tempfile::tempdir().unwrap();
    daemon(dir.path());
    let mut ruvi = Ruvi::new();
    let (view, _) = open(dir.path(), &mut ruvi).await;
    {
        let mut open = view.lock();
        let open = open.as_mut().unwrap();
        open.page = Page::Waiting(0, Browser::NoPage);
        open.address = Some(PAGE.to_owned());
    }
    let (browsing, host) = (view.clone(), ruvi.host.clone());
    let done = tokio::spawn(async move { browsing.browse(&host).await });
    ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    let call = ruvi.call().await;
    let refused = json!({ "code": PERMISSION_DENIED, "message": "no" });
    ruvi.host
        .complete(&json!({ "id": call["id"], "error": refused }));
    let shown = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    done.await.unwrap();
    let shown = text(&shown);
    assert!(
        shown.contains("open-links") && shown.contains(PAGE),
        "{shown}"
    );
}

/// The window sends what the user pastes, and only for its own field.
#[tokio::test]
async fn a_pasted_code_goes_to_the_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let asked = daemon(dir.path());
    let mut ruvi = Ruvi::new();
    let (view, _) = open(dir.path(), &mut ruvi).await;
    view.lock().as_mut().unwrap().page = Page::Code(0, Browser::Opened);

    let other = json!({ "view": 9, "text": "4/abc" });
    assert_eq!(view.field(&other), None);
    let code = view
        .field(&json!({ "view": VIEW, "text": "4/abc" }))
        .unwrap();
    let (sending, host) = (view.clone(), ruvi.host.clone());
    let sent = tokio::spawn(async move { sending.send_code(&host, code).await });
    let shown = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert!(
        text(&shown).contains("Checking the code"),
        "{}",
        text(&shown)
    );
    assert_eq!(shown["field"], Value::Null);
    sent.await.unwrap();
    assert!(asked.lock().unwrap().iter().any(|m| m == "sign_in/code"));
    // A second Enter finds no field.
    assert_eq!(view.field(&json!({ "view": VIEW, "text": "4/abc" })), None);
}
