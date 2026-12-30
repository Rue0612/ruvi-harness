//! The window of spending limits.

use std::path::PathBuf;

use super::*;
use crate::test_daemon::{Ruvi, fake};
use ruvi_plugin_sdk::protocol::methods as host_methods;

/// Empty lines and the note at the end take no cursor.
#[test]
fn only_the_limits_take_the_cursor() {
    let mut open = Open {
        view: 0,
        cols: None,
        socket: PathBuf::from("daemon.sock").into(),
        back: "<BS>".to_owned(),
        agent: None,
        limits: Limits::default(),
        at: None,
        rows: Vec::new(),
    };
    let view = open.list();
    let can = view.selectable.unwrap();
    assert_ne!(can, Vec::<usize>::new());
    for (at, line) in view.lines.iter().enumerate() {
        let text: String = line.iter().map(|span| span.text.as_str()).collect();
        let note = text.is_empty() || text.starts_with("Only you");
        assert_eq!(can.contains(&at), !note, "line {at}: {text:?}");
    }
}

#[tokio::test]
async fn showing_twice_reuses_the_existing_float() {
    let dir = tempfile::tempdir().unwrap();
    let limits = json!({
        "all": { "cost": { "used": 0 }, "tokens": { "used": 0 } },
        "each": { "cost": {}, "tokens": {} }
    });
    fake(dir.path(), &[("limit/list", limits)]);
    let mut ruvi = Ruvi::new();
    let view = LimitsView::default();

    let (shown, host) = (view.clone(), ruvi.host.clone());
    let socket: Daemon = dir.path().join("daemon.sock").into();
    let first = tokio::spawn(async move {
        shown.show(&host, socket, KeysConfig::default(), None).await;
    });
    ruvi.take(host_methods::UI_OPEN, &json!({ "view": 6 }))
        .await;
    first.await.unwrap();

    let (shown, host) = (view.clone(), ruvi.host.clone());
    let socket: Daemon = dir.path().join("daemon.sock").into();
    let second = tokio::spawn(async move {
        shown.show(&host, socket, KeysConfig::default(), None).await;
    });
    let updated = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(updated["view"], 6);
    second.await.unwrap();
}
