//! Tells everyone who shows it that something changed.

use std::sync::Arc;

use tokio::sync::watch;

/// Says that what it is about changed, to all who listen.
#[derive(Clone, Debug)]
pub struct News(Arc<watch::Sender<()>>);

impl Default for News {
    fn default() -> Self {
        Self(Arc::new(watch::Sender::new(())))
    }
}

impl News {
    /// Something changed.
    pub fn tell(&self) {
        self.0.send_replace(());
    }

    /// Hears every change from now on.
    pub fn listen(&self) -> watch::Receiver<()> {
        self.0.subscribe()
    }
}
