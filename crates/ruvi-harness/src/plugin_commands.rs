//! The windows of what agents may run and of their notes, and the text fields
//! of windows.

use serde_json::Value;

use super::{Plugin, Session};
use crate::notes_view::Project;

impl Plugin {
    /// Opens the project's list of commands.
    pub(super) fn show_commands(&self) {
        let Some((root, session)) = self.project().filter(|_| self.needs_ui("commands")) else {
            return;
        };
        let (view, host) = (self.windows.commands.clone(), self.host.clone());
        let keys = session.config.keys.clone();
        tokio::spawn(async move { view.show(&host, session.socket(), root, keys).await });
    }

    /// Opens the notes that the project keeps.
    pub(super) fn show_notes(&self) {
        let Some((root, session)) = self.project().filter(|_| self.needs_ui("notes")) else {
            return;
        };
        let (view, host) = (self.windows.notes.clone(), self.host.clone());
        let of = Project {
            root,
            socket: session.socket(),
            keys: session.config.keys.clone(),
        };
        tokio::spawn(async move { view.show(&host, of, None).await });
    }

    /// Takes a `ui/closed`. The home counts the commands and notes again.
    pub(super) fn commands_closed(&self, params: &Value) {
        if !self.windows.commands.closed(params) && !self.windows.notes.closed(params) {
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
        // The code that the user pasted in the window of sign-ins.
        if let Some(code) = self.home.sign_ins.field(params) {
            let (view, host) = (self.home.sign_ins.clone(), self.host.clone());
            tokio::spawn(async move { view.send_code(&host, code).await });
            return;
        }
        if !self.chats.access.submitted(&self.host, params)
            && !self.code_map.submitted(&self.host, params)
            && !self.windows.notes.submitted(&self.host, params)
        {
            self.windows.commands.submitted(&self.host, params);
        }
    }
}
