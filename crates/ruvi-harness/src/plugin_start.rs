//! What the plugin does when Ruvi starts it, which is in every window
//! (harness decision 0053): with `teams` off it says and does nothing until
//! used.

use super::{Level, Plugin};

impl Plugin {
    /// Takes `initialized`.
    pub(super) fn initialized(&mut self) {
        self.ready = true;
        if self.session.as_ref().is_some_and(|s| s.config.teams) {
            self.tell_problems();
            #[cfg(unix)]
            self.follow_teams();
        }
    }

    /// Shows what `initialize` found wrong, once.
    pub(super) fn tell_problems(&mut self) {
        if !self.ready {
            return;
        }
        for problem in std::mem::take(&mut self.problems) {
            self.tell_user(Level::Warn, &problem);
        }
    }

    /// Cleans up plugin background tasks and saved state on exit.
    pub(super) async fn finish(&self) {
        #[cfg(unix)]
        {
            self.chats.finish().await;
            self.watcher.stop();
            if let Some(session) = &self.session {
                self.texts.finish(session.config.saved_chats_days);
            }
        }
    }
}
