//! Shared singleton floating-window helper (`ui/open`, `ui/update`, `ui/close`)
//! so reopening an already open float updates it in place (or replaces it cleanly)
//! instead of stranding a duplicate window in Ruvi.

use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};

use ruvi_plugin_sdk::protocol::{
    Level, UiOpenResult, UiResizedParams, UiUpdateParams, View, ViewId, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde_json::Value;

/// Handle metadata for a floating window whose rendering depends on outer state.
pub(crate) trait FloatHandle {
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
}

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
    /// Renders the view content after a resize (defaults to [`Self::render`]).
    fn render_resized(&mut self) -> View {
        self.render()
    }
}

/// Result of showing a singleton float.
pub(crate) enum Outcome<T> {
    /// An existing open float was updated in place via `ui/update`.
    Reused,
    /// A new float was opened via `ui/open`.
    Opened {
        /// Newly opened Ruvi view id.
        view: ViewId,
        /// Initial column width reported by Ruvi, if any.
        cols: Option<u16>,
        /// Any concurrently opened float that was displaced and closed.
        displaced: Option<T>,
    },
    /// Opening failed, or the float closed before a fallback reopen could run.
    Failed,
}

impl<T> Outcome<T> {
    /// Returns `true` when the float is now shown (either reused or newly opened).
    pub(crate) fn is_shown(&self) -> bool {
        matches!(self, Self::Reused | Self::Opened { .. })
    }

    /// Returns `(view, cols)` when a new float opened and Ruvi reported its initial width.
    pub(crate) fn opened_cols(&self) -> Option<(ViewId, u16)> {
        match self {
            Self::Opened {
                view,
                cols: Some(cols),
                ..
            } => Some((*view, *cols)),
            _ => None,
        }
    }
}

struct HandleOps<T> {
    view_id: fn(&T) -> ViewId,
    set_view_id: fn(&mut T, ViewId),
    cols: fn(&T) -> Option<u16>,
    set_cols: fn(&mut T, Option<u16>),
}

impl<T> Copy for HandleOps<T> {}
impl<T> Clone for HandleOps<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: FloatState> HandleOps<T> {
    fn for_state() -> Self {
        Self {
            view_id: FloatState::view_id,
            set_view_id: FloatState::set_view_id,
            cols: FloatState::cols,
            set_cols: FloatState::set_cols,
        }
    }
}

impl<T: FloatHandle> HandleOps<T> {
    fn for_handle() -> Self {
        Self {
            view_id: FloatHandle::view_id,
            set_view_id: FloatHandle::set_view_id,
            cols: FloatHandle::cols,
            set_cols: FloatHandle::set_cols,
        }
    }
}

/// Locks a mutex, recovering the inner state if a prior holder panicked.
pub(crate) fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while holding the lock leaves the state usable.
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Handles a `ui/closed` notification for a `Mutex<Option<T>>` float slot.
/// Returns `true` when the closed view belonged to `slot`.
pub(crate) fn closed<T: FloatState>(slot: &Mutex<Option<T>>, params: &Value) -> bool {
    closed_in(slot, |s| Some(s), FloatState::view_id, params).is_some()
}

/// Handles a `ui/closed` notification for a float slot projected out of `Mutex<S>`.
/// Returns the removed window state when the closed view matched.
pub(crate) fn closed_in<S, T>(
    state: &Mutex<S>,
    project: impl FnOnce(&mut S) -> Option<&mut Option<T>>,
    view_id: impl Fn(&T) -> ViewId,
    params: &Value,
) -> Option<T> {
    let ViewRef { view } = ViewRef::deserialize(params).ok()?;
    let mut guard = lock(state);
    project(&mut guard)?.take_if(|open| view_id(open) == view)
}

/// Handles a `ui/resized` notification for a `Mutex<Option<T>>` float slot.
pub(crate) fn resized<T: FloatState>(slot: &Mutex<Option<T>>, host: &Host, params: &Value) {
    if let Ok(params) = UiResizedParams::deserialize(params) {
        lay_out(slot, host, params.view, params.cols);
    }
}

/// Re-renders `slot` for `cols` columns when `view` matches and the lines change.
pub(crate) fn lay_out<T: FloatState>(
    slot: &Mutex<Option<T>>,
    host: &Host,
    view: ViewId,
    cols: u16,
) {
    let update = {
        let mut guard = lock(slot);
        let Some(shown) = guard.as_mut().filter(|o| o.view_id() == view) else {
            return;
        };
        let before = shown.render_resized().lines;
        shown.set_cols(Some(cols));
        let content = shown.render_resized();
        if content.lines == before {
            return;
        }
        UiUpdateParams { view, content }
    };
    let host = host.clone();
    tokio::spawn(async move {
        let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
    });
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
    next: T,
) -> Option<(ViewId, u16)> {
    show_with_hook(slot, host, next, |_| async {})
        .await
        .opened_cols()
}

/// Shows `next` in `slot`, awaiting `on_replaced(prev)` before `ui/update` when
/// an existing float is reused, and returning the full [`Outcome`].
pub(crate) async fn show_with_hook<T, F, Fut>(
    slot: &Mutex<Option<T>>,
    host: &Host,
    next: T,
    on_replaced: F,
) -> Outcome<T>
where
    T: FloatState,
    F: FnOnce(T) -> Fut,
    Fut: Future<Output = ()>,
{
    Box::pin(show_core(
        slot,
        |s| Some(s),
        |_, item: &mut T| Some(item.render()),
        HandleOps::for_state(),
        host,
        next,
        on_replaced,
    ))
    .await
}

/// Shows `next` in a float slot projected out of a larger `Mutex<S>`.
pub(crate) async fn show_in<S, T: FloatState>(
    state: &Mutex<S>,
    project: impl Fn(&mut S) -> Option<&mut Option<T>>,
    host: &Host,
    next: T,
) -> Outcome<T> {
    Box::pin(show_core(
        state,
        project,
        |_, item: &mut T| Some(item.render()),
        HandleOps::for_state(),
        host,
        next,
        |_| async {},
    ))
    .await
}

/// Shows `next` in a float slot projected out of `Mutex<S>`, rendering with `&mut S`.
pub(crate) async fn show_in_with<S, T: FloatHandle>(
    state: &Mutex<S>,
    project: impl Fn(&mut S) -> Option<&mut Option<T>>,
    render: impl Fn(&mut S, &mut T) -> Option<View>,
    host: &Host,
    next: T,
) -> Outcome<T> {
    Box::pin(show_core(
        state,
        project,
        render,
        HandleOps::for_handle(),
        host,
        next,
        |_| async {},
    ))
    .await
}

/// Closes any existing float in `slot`, opens `next` in a fresh float via
/// `ui/open`, closes any concurrently displaced float, and returns the opened
/// `(ViewId, Option<u16>)` on success.
pub(crate) async fn replace<T: FloatState>(
    slot: &Mutex<Option<T>>,
    host: &Host,
    next: T,
) -> Option<(ViewId, Option<u16>)> {
    let prev = lock(slot).take();
    if let Some(prev) = prev {
        close(host, prev.view_id()).await;
    }
    match Box::pin(open_new_core(
        slot,
        |s| Some(s),
        |_, item: &mut T| Some(item.render()),
        HandleOps::for_state(),
        host,
        next,
    ))
    .await
    {
        Outcome::Opened { view, cols, .. } => Some((view, cols)),
        Outcome::Reused | Outcome::Failed => None,
    }
}

async fn show_core<S, T, F, Fut>(
    state: &Mutex<S>,
    project: impl Fn(&mut S) -> Option<&mut Option<T>>,
    render: impl Fn(&mut S, &mut T) -> Option<View>,
    ops: HandleOps<T>,
    host: &Host,
    mut next: T,
    on_replaced: F,
) -> Outcome<T>
where
    F: FnOnce(T) -> Fut,
    Fut: Future<Output = ()>,
{
    let existing = {
        let mut guard = lock(state);
        if let Some(prev) = project(&mut guard).and_then(Option::take) {
            let prev_id = (ops.view_id)(&prev);
            (ops.set_view_id)(&mut next, prev_id);
            (ops.set_cols)(&mut next, (ops.cols)(&prev));
            let Some(content) = render(&mut guard, &mut next) else {
                if let Some(slot) = project(&mut guard) {
                    *slot = Some(prev);
                }
                return Outcome::Failed;
            };
            if let Some(slot) = project(&mut guard) {
                *slot = Some(next);
            }
            Ok((prev, prev_id, content))
        } else {
            Err(next)
        }
    };
    let next = match existing {
        Ok((prev, prev_id, content)) => {
            on_replaced(prev).await;
            if Box::pin(update_existing(host, prev_id, content)).await {
                return Outcome::Reused;
            }
            let reopen = {
                let mut guard = lock(state);
                project(&mut guard).and_then(|slot| slot.take_if(|o| (ops.view_id)(o) == prev_id))
            };
            close(host, prev_id).await;
            let Some(mut reopen) = reopen else {
                return Outcome::Failed;
            };
            (ops.set_cols)(&mut reopen, None);
            reopen
        }
        Err(next) => next,
    };
    Box::pin(open_new_core(state, project, render, ops, host, next)).await
}

async fn open_new_core<S, T>(
    state: &Mutex<S>,
    project: impl Fn(&mut S) -> Option<&mut Option<T>>,
    render: impl Fn(&mut S, &mut T) -> Option<View>,
    ops: HandleOps<T>,
    host: &Host,
    mut next: T,
) -> Outcome<T> {
    let content = {
        let mut guard = lock(state);
        render(&mut guard, &mut next)
    };
    let Some(content) = content else {
        return Outcome::Failed;
    };
    match host
        .request::<_, UiOpenResult>(methods::UI_OPEN, &content)
        .await
    {
        Ok(UiOpenResult { view, cols, .. }) => {
            (ops.set_view_id)(&mut next, view);
            let stored = {
                let mut guard = lock(state);
                project(&mut guard).map(|slot| slot.replace(next))
            };
            let Some(displaced) = stored else {
                close(host, view).await;
                return Outcome::Failed;
            };
            if let Some(old) = displaced.as_ref().filter(|old| (ops.view_id)(old) != view) {
                close(host, (ops.view_id)(old)).await;
            }
            Outcome::Opened {
                view,
                cols,
                displaced,
            }
        }
        Err(err) => {
            crate::plugin::show(host, true, Level::Error, err.message).await;
            Outcome::Failed
        }
    }
}

#[cfg(test)]
#[path = "singleton_float_tests.rs"]
mod tests;
