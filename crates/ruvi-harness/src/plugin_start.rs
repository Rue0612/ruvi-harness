//! What the plugin does when Ruvi starts it, which is in every window
//! (harness decision 0053): with `teams` off it says and does nothing until
//! used.

use super::{Level, Plugin};

impl Plugin {
    /// Takes `initialized`.
    pub(super) fn initialized(&mut self) {
        self.ready = true;
        #[cfg(unix)]
        if let Some(session) = &self.session {
            session.daemon.attach();
        }
        if self.session.as_ref().is_some_and(|s| s.config.teams) {
            self.tell_problems();
            #[cfg(unix)]
            self.follow_teams();
        }
    }

    /// A start of the daemon that failed may be tried again.
    #[cfg(unix)]
    pub(super) fn new_action(&self) {
        if let Some(session) = &self.session {
            session.daemon.new_action();
        }
    }

    /// A screen may be opening: looks, without starting the daemon, whether
    /// it should be replaced.
    #[cfg(unix)]
    pub(super) fn check_daemon(&self) {
        if let Some(session) = &self.session {
            let daemon = session.daemon.clone();
            tokio::task::spawn_blocking(move || daemon.check());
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
}
