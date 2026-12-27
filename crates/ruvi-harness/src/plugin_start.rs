//! What the plugin does when Ruvi starts it, which is in every window
//! (harness decision 0053): with `teams` off it says and does nothing until
//! used.

use std::sync::Arc;

use ruvi_harnessd::config::HarnessConfig;
use ruvi_plugin_sdk::protocol::{Capability, InitializeParams, PROTOCOL_VERSION};

use super::{Level, Plugin, REQUIRED_GRANTS, Session};

impl Plugin {
    /// Takes `initialize`.
    pub(super) fn initialize(&mut self, params: InitializeParams) {
        if params.protocol_version != PROTOCOL_VERSION {
            eprintln!(
                "ruvi-harness: Ruvi speaks plugin protocol {}, this plugin {PROTOCOL_VERSION}",
                params.protocol_version
            );
        }
        let missing: Vec<&str> = REQUIRED_GRANTS
            .iter()
            .copied()
            .filter(|g| !params.granted.contains(g))
            .map(Capability::name)
            .collect();
        if !missing.is_empty() {
            self.problems.push(format!(
                "add {} to allow in its [plugin.ruvi-harness] table (:help plugin-api)",
                missing.join(", ")
            ));
        }
        let (config, problem) = HarnessConfig::from_value(&params.config);
        self.problems.extend(problem);
        self.help.set(&params.granted);
        self.granted = params.granted;
        self.session = Some(Session {
            root: params.root,
            data_dir: params.data_dir,
            config: Arc::new(config),
        });
    }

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
}
