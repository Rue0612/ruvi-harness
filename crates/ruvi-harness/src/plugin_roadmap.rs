//! `:Harness plan`: the plan of the project in its tab.

use super::{Plugin, show};
use crate::roadmap_view::Source;

impl Plugin {
    /// Opens the plan of the project, or goes to the open one.
    pub(super) fn open_plan(&self) {
        let Some((root, session)) = self.project().filter(|_| self.needs_ui("plan")) else {
            return;
        };
        let socket = session.socket();
        let (view, host) = (self.roadmap.clone(), self.host.clone());
        tokio::spawn(async move {
            if let Err((level, problem)) = view.open(&host, Source { root, socket }).await {
                show(&host, true, level, problem).await;
            }
        });
    }
}
