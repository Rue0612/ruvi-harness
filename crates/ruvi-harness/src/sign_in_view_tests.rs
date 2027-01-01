//! The window of sign-ins against a fake daemon and a fake Ruvi.

use std::path::Path;

use super::*;
use crate::sign_in_rows::Account;
use crate::test_daemon::{Ruvi, serve};
use ruvi_plugin_sdk::protocol::{PERMISSION_DENIED, methods as host_methods};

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
    // Only the lines that do something take the cursor.
    let can = opened["selectable"].as_array().unwrap();
    assert_eq!(can.first(), Some(&opened["cursor"]));
    assert!(can.len() < opened["lines"].as_array().unwrap().len());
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

/// A daemon with two agents, where `sign_in/end` blocks until released.
fn two_agent_daemon(
    dir: &Path,
    release_end: Option<Arc<std::sync::Barrier>>,
) -> Arc<Mutex<Vec<String>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    serve(dir.join("daemon.sock"), move |request| {
        let method = request["method"].as_str().unwrap();
        seen.lock().unwrap().push(method.to_owned());
        let result = match method {
            "sign_in/list" => json!({ "signIns": [
                {
                    "agent": "claude", "name": "Claude", "program": "Claude Code",
                    "account": { "name": "me", "plan": "max", "endsAt": null },
                    "problem": null, "missing": null, "keptIn": "/data/kept",
                },
                {
                    "agent": "codex", "name": "Codex", "program": "Codex CLI",
                    "account": null, "problem": null, "missing": null, "keptIn": "/data/codex",
                },
            ] }),
            "sign_in/end" => {
                if let Some(barrier) = &release_end {
                    barrier.wait();
                }
                json!({ "account": null })
            }
            _ => json!({ "account": null }),
        };
        Some(json!([{ "id": request["id"], "result": result }]))
    });
    asked
}

#[tokio::test]
async fn showing_twice_reuses_the_existing_float_and_cancels_waiting_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let asked = daemon(dir.path());
    let mut ruvi = Ruvi::new();
    let (view, _) = open(dir.path(), &mut ruvi).await;
    view.lock().as_mut().unwrap().page = Page::Waiting(0, Browser::Opened);

    let (shown, host, socket) = (
        view.clone(),
        ruvi.host.clone(),
        dir.path().join("daemon.sock"),
    );
    let second = tokio::spawn(async move { shown.show(&host, socket.into(), None).await });
    let updated = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(updated["view"], VIEW);
    second.await.unwrap();
    assert!(asked.lock().unwrap().iter().any(|m| m == "sign_in/cancel"));
    assert_eq!(view.lock().as_ref().unwrap().view, VIEW);
}

#[tokio::test]
async fn failed_ui_update_closes_stale_float_and_opens_a_new_one() {
    let dir = tempfile::tempdir().unwrap();
    daemon(dir.path());
    let mut ruvi = Ruvi::new();
    let (view, _) = open(dir.path(), &mut ruvi).await;

    let (shown, host, socket) = (
        view.clone(),
        ruvi.host.clone(),
        dir.path().join("daemon.sock"),
    );
    let second = tokio::spawn(async move { shown.show(&host, socket.into(), None).await });
    let update = ruvi.call().await;
    assert_eq!(update["method"], host_methods::UI_UPDATE);
    ruvi.host.complete(&json!({
        "id": update["id"],
        "error": { "code": -32000, "message": "stale view" }
    }));
    let close = ruvi.take(host_methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(close["view"], VIEW);
    let reopened = ruvi
        .take(host_methods::UI_OPEN, &json!({ "view": 42 }))
        .await;
    assert_eq!(reopened["title"], "Set up Claude for the agents");
    second.await.unwrap();
    assert_eq!(view.lock().as_ref().unwrap().view, 42);
}

#[tokio::test]
async fn multi_agent_back_key_and_row_return_to_agent_list() {
    let dir = tempfile::tempdir().unwrap();
    two_agent_daemon(dir.path(), None);
    let mut ruvi = Ruvi::new();
    let view = SignInView::default();
    let (shown, host, socket) = (
        view.clone(),
        ruvi.host.clone(),
        dir.path().join("daemon.sock"),
    );
    let opening =
        tokio::spawn(async move { shown.show(&host, socket.into(), Some("claude")).await });
    let opened = ruvi
        .take(host_methods::UI_OPEN, &json!({ "view": VIEW }))
        .await;
    opening.await.unwrap();
    let keys = opened["keys"].as_array().unwrap();
    assert!(
        keys.iter()
            .any(|k| k["action"] == BACK && k["key"] == BACK_KEY),
        "{keys:?}"
    );
    let row = view
        .key(&json!({ "view": VIEW, "action": BACK, "line": 0 }))
        .unwrap();
    assert_eq!(row, Row::Back);
    let (taking, host) = (view.clone(), ruvi.host.clone());
    let taken = tokio::spawn(async move { taking.take(&host, row).await });
    let back_screen = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(back_screen["title"], "Sign-ins");
    assert!(!taken.await.unwrap());
}

#[tokio::test]
async fn sign_out_shows_loading_state_before_daemon_responds() {
    let dir = tempfile::tempdir().unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    two_agent_daemon(dir.path(), Some(Arc::clone(&barrier)));
    let mut ruvi = Ruvi::new();
    let view = SignInView::default();
    let (shown, host, socket) = (
        view.clone(),
        ruvi.host.clone(),
        dir.path().join("daemon.sock"),
    );
    let opening =
        tokio::spawn(async move { shown.show(&host, socket.into(), Some("claude")).await });
    ruvi.take(host_methods::UI_OPEN, &json!({ "view": VIEW }))
        .await;
    opening.await.unwrap();

    let (taking, host) = (view.clone(), ruvi.host.clone());
    let signing_out = tokio::spawn(async move { taking.take(&host, Row::SignOut(0)).await });
    let loading = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert!(
        text(&loading).contains("Signing out of Claude"),
        "{}",
        text(&loading)
    );
    let release = tokio::task::spawn_blocking(move || barrier.wait());
    let after = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    release.await.unwrap();
    assert_eq!(after["title"], "Set up Claude for the agents");
    assert!(signing_out.await.unwrap());
}

#[tokio::test]
async fn wait_closed_unblocks_when_float_is_closed() {
    let dir = tempfile::tempdir().unwrap();
    daemon(dir.path());
    let mut ruvi = Ruvi::new();
    let (view, _) = open(dir.path(), &mut ruvi).await;
    let waiter = {
        let view = view.clone();
        tokio::spawn(async move { view.wait_closed().await })
    };
    tokio::task::yield_now().await;
    assert!(!waiter.is_finished());
    view.closed(&json!({ "view": VIEW }));
    waiter.await.unwrap();
}

/// Rows of text that `view` has room for in a terminal of 28 rows: without
/// Ruvi's two, and the window's own six around the text.
fn room(view: &View) -> usize {
    usize::from(view.height.unwrap()) * 26 / 100 - 6
}

#[test]
fn every_page_fits_in_a_terminal_of_28_rows() {
    let agent = |name: &str| SignIn {
        agent: name.to_owned(),
        name: "Claude".to_owned(),
        program: "Claude Code".to_owned(),
        ..SignIn::default()
    };
    let missing = SignIn {
        missing: Some(vec!["api.anthropic.com".to_owned()]),
        ..agent("missing")
    };
    let account = Account {
        name: Some("you@example.com".to_owned()),
        plan: Some("max".to_owned()),
        ends_at: Some("2027-06-01".to_owned()),
    };
    let signed_in = SignIn {
        account: Some(account),
        ..agent("signed in")
    };
    let address = "a".repeat(480);
    let failed = Browser::Failed("no browser".to_owned(), address);
    let mut open = Open {
        view: 1,
        cols: Some(68),
        socket: Path::new("").to_path_buf().into(),
        agents: vec![agent("new"), missing, signed_in],
        page: Page::Agents,
        problem: Some("It did not work.".to_owned()),
        address: None,
        rows: Vec::new(),
    };
    for page in [
        Page::Agents,
        Page::Agent(0),
        Page::Agent(1),
        Page::Agent(2),
        Page::Waiting(0, Browser::Refused),
        Page::Waiting(0, failed),
        Page::SigningOut(2),
    ] {
        open.page = page;
        let view = open.view();
        let (lines, room) = (view.lines.len(), room(&view));
        assert!(lines <= room, "{:?}: {lines} > {room}", open.page);
    }
}
