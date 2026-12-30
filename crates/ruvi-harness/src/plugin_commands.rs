//! The window of what agents may run, and the text fields of windows.

use serde_json::Value;

use super::{Plugin, Session};

impl Plugin {
    /// Opens the project's list of commands.
    pub(super) fn show_commands(&self) {
        let Some((root, session)) = self.project() else {
            return;
        };
        let (view, host) = (self.windows.commands.clone(), self.host.clone());
        let keys = session.config.keys.clone();
        tokio::spawn(async move { view.show(&host, session.socket(), root, keys).await });
    }

    /// Takes a `ui/closed`. The home counts the commands again.
    pub(super) fn commands_closed(&self, params: &Value) {
        if !self.windows.commands.closed(params) {
            return;
        }
        let place = self.session.as_ref().map(Session::place);
        if let (Some(tab), Some(place)) = (self.home.tab(), place) {
            let home = self.home.clone();
            // A problem is shown in the home.
            tokio::spawn(async move { home.ask(tab, place).await });
        }
    }

    /// Takes the text of a window's field.
    pub(super) fn field_submit(&self, params: &Value) {
        if !self.chats.access.submitted(&self.host, params)
            && !self.code_map.submitted(&self.host, params)
        {
            self.windows.commands.submitted(&self.host, params);
        }
    }
}
