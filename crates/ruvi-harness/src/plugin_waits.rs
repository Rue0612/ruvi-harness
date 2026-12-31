//! The window of everything that waits, as the user opens and leaves it
//! (harness decision `0137`).

use ruvi_plugin_sdk::protocol::{Level, UiPendingOpenParams};
use serde_json::json;

use super::Plugin;
use crate::waits_list::{Goes, Scope};
use crate::waits_view::{About, OLD_RUVI, Pressed, waits_for_reading};

impl Plugin {
    /// Opens it for what is in `scope`, which is called `name`.
    pub(super) fn show_waits(&self, scope: Scope, name: String) {
        let Some(session) = self.session.as_ref().filter(|_| self.needs_ui("map")) else {
            return;
        };
        if !waits_for_reading(&session.version) {
            return self.tell_user(Level::Warn, OLD_RUVI);
        }
        let about = About {
            scope,
            name,
            keys: session.config.keys.clone(),
            waits: self.waits.clone(),
            chats: self.chats.clone(),
            socket: session.socket(),
        };
        let (view, host) = (self.windows.waits.clone(), self.host.clone());
        tokio::spawn(async move { view.show(&host, about).await });
    }

    /// Goes where the user chose in it.
    pub(super) fn waits_pressed(&self, pressed: Pressed) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        match pressed {
            Pressed::Handled => {}
            Pressed::Open(id, Goes::Pending) => {
                let map = false;
                self.pending_open(json!(UiPendingOpenParams { id, map }));
            }
            Pressed::Open(_, Goes::Chat((root, agent))) => {
                self.chat(agent, root, session.socket());
            }
        }
    }
}

#[cfg(test)]
#[path = "plugin_waits_tests.rs"]
mod tests;
