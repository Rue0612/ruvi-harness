//! The window of a team's folders and files, as the screen of teams keeps
//! it: opened, drawn again and closed.

use std::collections::BTreeSet;

use ruvi_plugin_sdk::protocol::{Level, UiResizedParams, UiUpdateParams, ViewId, ViewRef, methods};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde_json::Value;

use super::AreasScreen;
use crate::areas_window::{self as window, Window};
use crate::plugin::show;
use crate::singleton_float;

impl AreasScreen {
    /// Takes a `ui/resized`.
    pub fn resized(&self, host: &Host, params: &Value) {
        if let Ok(params) = UiResizedParams::deserialize(params) {
            self.lay_out(host, params.view.0, params.cols);
        }
    }

    /// Draws the window again for `cols` columns, when `view` is its own and
    /// that changes a line.
    fn lay_out(&self, host: &Host, view: u64, cols: u16) {
        let content = self.with(|state| {
            let window = state.window.as_mut().filter(|w| w.view == view)?;
            let counts = state.counts.as_ref();
            window.refit(cols, &state.draft, counts, &state.source.keys)
        });
        let Some(content) = content.flatten() else {
            return;
        };
        let update = UiUpdateParams {
            view: ViewId(view),
            content,
        };
        let host = host.clone();
        tokio::spawn(async move {
            let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
        });
    }

    /// Opens the window of `team`.
    pub(super) async fn look_in(&self, host: &Host, team: u64) {
        let marked = BTreeSet::new();
        let listed = self.with(|s| {
            let counts = s.counts.as_ref();
            window::list(&s.draft, counts, team, &marked, &s.source.keys, None)
        });
        let Some((_list, lines)) = listed.flatten() else {
            return;
        };
        if lines.is_empty() {
            let empty = "this team has no folder yet: add one on its card".to_owned();
            return show(host, true, Level::Info, empty).await;
        }
        let window = Window {
            view: 0,
            cols: None,
            team,
            marked,
            lines,
        };
        let outcome = singleton_float::show_in_with(
            &self.state,
            |state| state.as_mut().map(|s| &mut s.window),
            |state, window| {
                let state = state.as_ref()?;
                let (view, lines) = window::list(
                    &state.draft,
                    state.counts.as_ref(),
                    window.team,
                    &window.marked,
                    &state.source.keys,
                    window.cols,
                )?;
                window.lines = lines;
                Some(view)
            },
            host,
            window,
        )
        .await;
        if let Some((view, cols)) = outcome.opened_cols() {
            self.lay_out(host, view.0, cols);
        }
    }

    /// Shows the window as it is now, or closes it when its team is empty.
    pub(super) async fn draw_window(&self, host: &Host) {
        let update = self.with(|state| {
            let window = state.window.as_mut()?;
            let counts = state.counts.as_ref();
            let (team, marked) = (window.team, &window.marked);
            let (list, lines) = window::list(
                &state.draft,
                counts,
                team,
                marked,
                &state.source.keys,
                window.cols,
            )?;
            let view = window.view;
            window.lines = lines;
            (!window.lines.is_empty()).then_some(UiUpdateParams {
                view: ViewId(view),
                content: list,
            })
        });
        let Some(update) = update.flatten() else {
            return self.close_window(host).await;
        };
        let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
    }

    pub(super) async fn close_window(&self, host: &Host) {
        if let Some(window) = self.with(|state| state.window.take()).flatten() {
            let view = ViewRef {
                view: ViewId(window.view),
            };
            let _ = host.request::<_, Value>(methods::UI_CLOSE, &view).await;
        }
    }
}
