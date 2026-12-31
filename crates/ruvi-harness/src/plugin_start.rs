//! What the plugin does when Ruvi starts it, which is in every window
//! (harness decision 0053): with `teams` off it says and does nothing until
//! used.

use std::path::PathBuf;
use std::sync::Arc;

use ruvi_harnessd::config::HarnessConfig;
use ruvi_plugin_sdk::protocol::{Capability, InitializeParams, PROTOCOL_VERSION, methods};

use super::{Level, Plugin, REQUIRED_GRANTS};
use crate::complete::{self, Item, Source};
#[cfg(unix)]
use crate::daemon::Daemon;
#[cfg(unix)]
use crate::home::Place;
#[cfg(unix)]
use crate::other_ruvis::{OtherRuvis, RUVIS_DIR};

/// What `initialize` told the plugin.
#[derive(Clone, Debug)]
pub(super) struct Session {
    pub(super) root: Option<PathBuf>,
    pub(super) data_dir: PathBuf,
    /// Of Ruvi.
    pub(super) version: String,
    pub(super) config: Arc<HarnessConfig>,
    #[cfg(unix)]
    pub(super) daemon: Daemon,
    /// The Ruvis of the other projects.
    #[cfg(unix)]
    pub(super) others: OtherRuvis,
}

impl Session {
    #[cfg(unix)]
    pub(super) fn socket(&self) -> Daemon {
        self.daemon.clone()
    }

    /// The values to complete, from a daemon that runs. Blocks on it.
    #[cfg(unix)]
    pub(super) fn complete(&self, source: Source) -> Vec<Item> {
        let root = self.root.as_deref();
        root.map(|root| complete::items(source, root, &self.daemon))
            .unwrap_or_default()
    }

    #[cfg(not(unix))]
    pub(super) fn complete(&self, _source: Source) -> Vec<Item> {
        Vec::new()
    }

    #[cfg(unix)]
    pub(super) fn place(&self) -> Place {
        Place {
            root: self.root.clone(),
            data_dir: self.data_dir.clone(),
            socket: self.socket(),
            others: self.others.clone(),
        }
    }
}

/// The notifications that the user's own keys send.
#[cfg(unix)]
pub(super) const USER_ACTS: &[&str] = &[
    methods::UI_INPUT_SUBMIT,
    methods::HOME_SHOW,
    methods::HOME_ACTION,
    methods::UI_KEY,
    methods::UI_FIELD_SUBMIT,
    methods::UI_PENDING_OPEN,
    methods::CHAT_OPEN,
];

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
        #[cfg(unix)]
        let daemon = Daemon::started_by(self.host.clone(), params.service_socket);
        self.chats.notes.files.keep_in(&params.data_dir);
        self.windows.notes.files.keep_in(&params.data_dir);
        self.session = Some(Session {
            #[cfg(unix)]
            daemon,
            #[cfg(unix)]
            others: OtherRuvis::new(self.chats.news().clone()),
            root: params.root,
            data_dir: params.data_dir,
            version: params.ruvi_version,
            config: Arc::new(config),
        });
    }

    /// Takes `initialized`.
    pub(super) fn initialized(&mut self) {
        self.ready = true;
        #[cfg(unix)]
        if let Some(session) = &self.session {
            session.daemon.attach();
        }
        if self.session.as_ref().is_some_and(|s| s.config.teams) {
            self.tell_problems();
        }
        #[cfg(unix)]
        self.follow_all();
    }

    /// Tells the other Ruvis what this one does, and hears them.
    #[cfg(unix)]
    fn follow_all(&self) {
        let Some(session) = self.session.as_ref().filter(|_| self.has_ui()) else {
            return;
        };
        let (others, dir) = (session.others.clone(), session.data_dir.join(RUVIS_DIR));
        tokio::task::spawn_blocking(move || {
            if let Err(err) = others.start(&dir) {
                eprintln!("ruvi-harness: the map has only this Ruvi's project: {err}");
            }
        });
        self.follow_waits(session);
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
