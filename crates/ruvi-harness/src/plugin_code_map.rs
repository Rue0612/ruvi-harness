//! Opening the code map (harness decision `0115`).

use super::Plugin;
use crate::code_map_screen::Source;

impl Plugin {
    /// Opens the map of the project's code, or goes to the open one.
    pub(super) fn open_code_map(&self) {
        let Some((root, session)) = self.project().filter(|_| self.needs_ui("code-map")) else {
            return;
        };
        let source = Source {
            root,
            socket: session.socket(),
            keys: session.config.keys.clone(),
        };
        let (screen, host) = (self.code_map.clone(), self.host.clone());
        tokio::spawn(async move { screen.open(&host, source).await });
    }
}
