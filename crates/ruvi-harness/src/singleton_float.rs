//! Shared singleton floating-window helper (`ui/open`, `ui/update`, `ui/close`)
//! modeled on `SignInView::show()`, so reopening an already open list float
//! updates it in place instead of stranding a duplicate window in Ruvi.

use std::sync::{Mutex, MutexGuard, PoisonError};

use ruvi_plugin_sdk::protocol::{
    Level, UiOpenResult, UiUpdateParams, View, ViewId, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::Value;

/// State of a single open floating window managed by [`show`].
pub(crate) trait FloatState {
    /// Current Ruvi view id.
    fn view_id(&self) -> ViewId;
    /// Sets the Ruvi view id once opened or reused.
    fn set_view_id(&mut self, id: ViewId);
    /// Known column width, if this view lays out for the host width.
    fn cols(&self) -> Option<u16> {
        None
    }
    /// Sets or clears the known column width.
    fn set_cols(&mut self, _cols: Option<u16>) {}
    /// Renders the view content for the current state.
    fn render(&mut self) -> View;
}

fn lock<T>(slot: &Mutex<Option<T>>) -> MutexGuard<'_, Option<T>> {
    // A panic while holding the lock leaves the state usable.
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn close(host: &Host, view: ViewId) {
    let _ = host
        .request::<_, Value>(methods::UI_CLOSE, &ViewRef { view })
        .await;
}

async fn update_existing(host: &Host, view: ViewId, content: View) -> bool {
    let update = UiUpdateParams { view, content };
    host.request::<_, Value>(methods::UI_UPDATE, &update)
        .await
        .is_ok()
}

/// Shows `next` in the singleton float backed by `slot`.
///
/// Reuses an existing open float via `ui/update`, falls back to `ui/close`
/// followed by `ui/open` if `ui/update` fails, and closes any displaced float
/// on concurrent opens. Returns `Some((view, cols))` when a new float opened
/// and Ruvi reported its initial column width.
pub(crate) async fn show<T: FloatState>(
    slot: &Mutex<Option<T>>,
    host: &Host,
    mut next: T,
) -> Option<(ViewId, u16)> {
    let existing = {
        let mut guard = lock(slot);
        if let Some(prev) = guard.take() {
            let prev_id = prev.view_id();
            next.set_view_id(prev_id);
            next.set_cols(prev.cols());
            let content = next.render();
            *guard = Some(next);
            Ok((prev_id, content))
        } else {
            Err(next)
        }
    };
    let next = match existing {
        Ok((prev_id, content)) => {
            if Box::pin(update_existing(host, prev_id, content)).await {
                return None;
            }
            let reopen = lock(slot).take_if(|o| o.view_id() == prev_id);
            close(host, prev_id).await;
            let mut reopen = reopen?;
            reopen.set_cols(None);
            reopen
        }
        Err(next) => next,
    };
    Box::pin(open_new(slot, host, next)).await
}

async fn open_new<T: FloatState>(
    slot: &Mutex<Option<T>>,
    host: &Host,
    mut next: T,
) -> Option<(ViewId, u16)> {
    let content = next.render();
    match host
        .request::<_, UiOpenResult>(methods::UI_OPEN, &content)
        .await
    {
        Ok(UiOpenResult { view, cols, .. }) => {
            next.set_view_id(view);
            let displaced = lock(slot).replace(next);
            if let Some(old) = displaced.filter(|old| old.view_id() != view) {
                close(host, old.view_id()).await;
            }
            cols.map(|cols| (view, cols))
        }
        Err(err) => {
            crate::plugin::show(host, true, Level::Error, err.message).await;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ruvi_plugin_sdk::protocol::{ViewKind, methods as host_methods};
    use serde_json::json;

    use super::*;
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
                lines: Vec::new(),
                width: Some(60),
                height: Some(50),
                list: true,
                cursor: None,
                selectable: None,
                field: None,
                copy: None,
                keys: Vec::new(),
            }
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
}
