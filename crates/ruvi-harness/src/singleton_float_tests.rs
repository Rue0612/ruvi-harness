//! Tests for the shared singleton floating-window helper.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ruvi_plugin_sdk::protocol::{Style, View, ViewId, ViewKind, methods as host_methods};
use serde_json::{Value, json};

use super::*;
use crate::mode::span;
use crate::test_daemon::Ruvi;

struct Dummy {
    view: ViewId,
    cols: Option<u16>,
    title: &'static str,
}

impl Dummy {
    fn new(title: &'static str) -> Self {
        Self {
            view: ViewId(0),
            cols: None,
            title,
        }
    }

    /// The title, cut to the columns it has.
    fn text(&self) -> String {
        let cols = self.cols.map_or(usize::MAX, usize::from);
        self.title.chars().take(cols).collect()
    }
}

impl FloatState for Dummy {
    fn view_id(&self) -> ViewId {
        self.view
    }

    fn set_view_id(&mut self, id: ViewId) {
        self.view = id;
    }

    fn cols(&self) -> Option<u16> {
        self.cols
    }

    fn set_cols(&mut self, cols: Option<u16>) {
        self.cols = cols;
    }

    fn render(&mut self) -> View {
        View {
            kind: ViewKind::Float,
            title: Some(self.title.to_owned()),
            lines: vec![vec![span(self.text(), Style::Normal)]],
            width: Some(60),
            height: Some(50),
            list: true,
            keys: Vec::new(),
            ..View::default()
        }
    }
}

struct Outer {
    open: Option<Dummy>,
    prefix: &'static str,
}

impl FloatHandle for Dummy {
    fn view_id(&self) -> ViewId {
        self.view
    }

    fn set_view_id(&mut self, id: ViewId) {
        self.view = id;
    }

    fn cols(&self) -> Option<u16> {
        self.cols
    }

    fn set_cols(&mut self, cols: Option<u16>) {
        self.cols = cols;
    }
}

#[tokio::test]
async fn reopen_reuses_existing_float_via_ui_update() {
    let mut ruvi = Ruvi::new();
    let slot = Arc::new(Mutex::new(None));

    let (s, h) = (Arc::clone(&slot), ruvi.host.clone());
    let first = tokio::spawn(async move { show(&s, &h, Dummy::new("First")).await });
    let opened = ruvi
        .take(host_methods::UI_OPEN, &json!({ "view": 7, "cols": 80 }))
        .await;
    assert_eq!(opened["title"], "First");
    assert_eq!(first.await.unwrap(), Some((ViewId(7), 80)));

    let (s, h) = (Arc::clone(&slot), ruvi.host.clone());
    let second = tokio::spawn(async move { show(&s, &h, Dummy::new("Second")).await });
    let updated = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(updated["view"], 7);
    assert_eq!(updated["title"], "Second");
    assert_eq!(second.await.unwrap(), None);
    assert_eq!(lock(&slot).as_ref().unwrap().view, ViewId(7));
}

#[tokio::test]
async fn failed_ui_update_closes_stale_float_and_opens_new_one() {
    let mut ruvi = Ruvi::new();
    let slot = Arc::new(Mutex::new(Some(Dummy {
        view: ViewId(7),
        cols: Some(80),
        title: "Old",
    })));

    let (s, h) = (Arc::clone(&slot), ruvi.host.clone());
    let reopen = tokio::spawn(async move { show(&s, &h, Dummy::new("Fresh")).await });
    let update = ruvi.call().await;
    assert_eq!(update["method"], host_methods::UI_UPDATE);
    ruvi.host.complete(&json!({
        "id": update["id"],
        "error": { "code": -32000, "message": "stale view" }
    }));
    let closed = ruvi.take(host_methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(closed["view"], 7);
    let opened = ruvi
        .take(host_methods::UI_OPEN, &json!({ "view": 11 }))
        .await;
    assert_eq!(opened["title"], "Fresh");
    assert_eq!(reopen.await.unwrap(), None);
    let guard = lock(&slot);
    let active = guard.as_ref().unwrap();
    assert_eq!(active.view, ViewId(11));
    assert_eq!(active.cols, None);
}

#[tokio::test]
async fn concurrent_opens_close_the_displaced_view() {
    let mut ruvi = Ruvi::new();
    let slot = Arc::new(Mutex::new(None));

    let (s1, h1) = (Arc::clone(&slot), ruvi.host.clone());
    let t1 = tokio::spawn(async move { show(&s1, &h1, Dummy::new("One")).await });
    let (s2, h2) = (Arc::clone(&slot), ruvi.host.clone());
    let t2 = tokio::spawn(async move { show(&s2, &h2, Dummy::new("Two")).await });

    let c1 = ruvi.call().await;
    let c2 = ruvi.call().await;
    assert_eq!(c1["method"], host_methods::UI_OPEN);
    assert_eq!(c2["method"], host_methods::UI_OPEN);

    ruvi.host
        .complete(&json!({ "id": c1["id"], "result": { "view": 1 } }));
    ruvi.host
        .complete(&json!({ "id": c2["id"], "result": { "view": 2 } }));

    let closed = ruvi.take(host_methods::UI_CLOSE, &Value::Null).await;
    assert!(closed["view"] == 1 || closed["view"] == 2, "{closed}");
    t1.await.unwrap();
    t2.await.unwrap();
    let active = lock(&slot).as_ref().unwrap().view;
    assert_ne!(active, ViewId(closed["view"].as_u64().unwrap()));
}

#[tokio::test]
async fn show_in_projects_nested_slot_and_reuses_on_reopen() {
    let mut ruvi = Ruvi::new();
    let state = Arc::new(Mutex::new(Outer {
        open: None,
        prefix: "Plan",
    }));

    let (s, h) = (Arc::clone(&state), ruvi.host.clone());
    let first =
        tokio::spawn(async move { show_in(&s, |o| Some(&mut o.open), &h, Dummy::new("A")).await });
    let opened = ruvi
        .take(host_methods::UI_OPEN, &json!({ "view": 3 }))
        .await;
    assert_eq!(opened["title"], "A");
    assert!(first.await.unwrap().is_shown());

    let (s, h) = (Arc::clone(&state), ruvi.host.clone());
    let second =
        tokio::spawn(async move { show_in(&s, |o| Some(&mut o.open), &h, Dummy::new("B")).await });
    let updated = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(updated["view"], 3);
    assert_eq!(updated["title"], "B");
    assert!(second.await.unwrap().is_shown());
    assert_eq!(lock(&state).open.as_ref().unwrap().view, ViewId(3));
}

#[tokio::test]
async fn show_in_with_renders_using_outer_state_and_closes_when_outer_gone() {
    let mut ruvi = Ruvi::new();
    let state = Arc::new(Mutex::new(Some(Outer {
        open: None,
        prefix: "Team",
    })));

    let (s, h) = (Arc::clone(&state), ruvi.host.clone());
    let opening = tokio::spawn(async move {
        show_in_with(
            &s,
            |o| o.as_mut().map(|outer| &mut outer.open),
            |o, d| {
                let outer = o.as_ref()?;
                Some(View {
                    kind: ViewKind::Float,
                    title: Some(format!("{}: {}", outer.prefix, d.title)),
                    ..View::default()
                })
            },
            &h,
            Dummy::new("Core"),
        )
        .await
    });
    let call = ruvi.call().await;
    assert_eq!(call["method"], host_methods::UI_OPEN);
    assert_eq!(call["params"]["title"], "Team: Core");
    // Clear outer state while UI_OPEN is in flight so the newly opened view is closed.
    *lock(&state) = None;
    ruvi.host
        .complete(&json!({ "id": call["id"], "result": { "view": 9 } }));
    let closed = ruvi.take(host_methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(closed["view"], 9);
    assert!(!opening.await.unwrap().is_shown());
}

#[tokio::test]
async fn show_with_hook_runs_hook_before_ui_update() {
    let mut ruvi = Ruvi::new();
    let slot = Arc::new(Mutex::new(Some(Dummy {
        view: ViewId(5),
        cols: None,
        title: "Old",
    })));
    let hook_calls = Arc::new(AtomicUsize::new(0));

    let (s, h, calls) = (
        Arc::clone(&slot),
        ruvi.host.clone(),
        Arc::clone(&hook_calls),
    );
    let task = tokio::spawn(async move {
        show_with_hook(&s, &h, Dummy::new("New"), move |prev| async move {
            assert_eq!(prev.title, "Old");
            calls.fetch_add(1, Ordering::SeqCst);
        })
        .await
    });
    let updated = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(hook_calls.load(Ordering::SeqCst), 1);
    assert_eq!(updated["view"], 5);
    assert_eq!(updated["title"], "New");
    assert!(task.await.unwrap().is_shown());
}

#[tokio::test]
async fn replace_closes_prior_and_concurrently_displaced_views() {
    let mut ruvi = Ruvi::new();
    let slot = Arc::new(Mutex::new(Some(Dummy {
        view: ViewId(4),
        cols: None,
        title: "Prior",
    })));

    let (s, h) = (Arc::clone(&slot), ruvi.host.clone());
    let first = tokio::spawn(async move { replace(&s, &h, Dummy::new("Fresh")).await });
    let closed = ruvi.take(host_methods::UI_CLOSE, &Value::Null).await;
    assert_eq!(closed["view"], 4);
    let c1 = ruvi.call().await;
    assert_eq!(c1["method"], host_methods::UI_OPEN);
    assert_eq!(c1["params"]["title"], "Fresh");

    // Race a second replace while the first UI_OPEN is in flight.
    let (s2, h2) = (Arc::clone(&slot), ruvi.host.clone());
    let second = tokio::spawn(async move { replace(&s2, &h2, Dummy::new("Racer")).await });
    let c2 = ruvi.call().await;
    assert_eq!(c2["method"], host_methods::UI_OPEN);
    assert_eq!(c2["params"]["title"], "Racer");

    ruvi.host
        .complete(&json!({ "id": c1["id"], "result": { "view": 10 } }));
    ruvi.host
        .complete(&json!({ "id": c2["id"], "result": { "view": 11 } }));
    let displaced = ruvi.take(host_methods::UI_CLOSE, &Value::Null).await;
    assert!(
        displaced["view"] == 10 || displaced["view"] == 11,
        "{displaced}"
    );
    assert!(first.await.unwrap().is_some());
    assert!(second.await.unwrap().is_some());
    let active = lock(&slot).as_ref().unwrap().view;
    assert_ne!(active, ViewId(displaced["view"].as_u64().unwrap()));
}

#[tokio::test]
async fn a_new_width_draws_again_only_when_a_line_changes() {
    let mut ruvi = Ruvi::new();
    let slot = Mutex::new(Some(Dummy::new("First")));
    let size = |view: u64, cols: u16| json!({ "view": view, "cols": cols, "rows": 9 });
    resized(&slot, &ruvi.host, &size(1, 3));
    resized(&slot, &ruvi.host, &size(0, 40));
    resized(&slot, &ruvi.host, &size(0, 3));
    let drawn = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(drawn["lines"][0][0]["text"], "Fir");
    assert!(drawn.get("cursor").is_none(), "{drawn}");
    assert!(ruvi.is_quiet());
}

#[test]
fn only_its_own_window_is_closed() {
    let slot = Mutex::new(Some(Dummy::new("First")));
    assert!(closed(&slot, &json!({ "view": 1 })).is_none());
    assert!(lock(&slot).is_some());
    assert!(closed(&slot, &json!({ "view": 0 })).is_some());
    assert!(lock(&slot).is_none());
}
