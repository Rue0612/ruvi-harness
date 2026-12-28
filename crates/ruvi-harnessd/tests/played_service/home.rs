//! One daemon at a time, on folders of its own.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use ruvi_harness_sandbox::SERVICES_ENV;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::played_service::{Daemon, Service, ask};

/// A daemon's folders, and the service that starts it.
pub struct Home {
    pub tmp: TempDir,
    pub service: Service,
}

impl Home {
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let service = Service::new(tmp.path());
        Self { tmp, service }
    }

    pub fn data(&self) -> PathBuf {
        self.tmp.path().join("data")
    }

    pub fn config(&self) -> PathBuf {
        self.tmp.path().join("config.toml")
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ruvi-harnessd"));
        command
            .env_remove(SERVICES_ENV)
            .args(args)
            .arg("--data-dir")
            .arg(self.data())
            .arg("--config")
            .arg(self.config())
            .stdin(Stdio::null());
        command
    }

    /// Starts a daemon and waits until it takes connections.
    pub fn start(&self, args: &[&str]) -> Daemon {
        self.service.start(&mut self.command(args))
    }
}

impl Daemon {
    pub fn call(&self, method: &str) -> Value {
        ask(&self.connect(), method, &json!({}))
    }
}
