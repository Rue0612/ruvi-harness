//! The test plays Ruvi's service for a real `ruvi-harnessd`: it opens the
//! connections and passes them in (decision `0082`).

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use rustix::net::sockopt::socket_peercred;
use rustix::process::Pid;
use ruvi_harness_sandbox::SERVICES_ENV;
use ruvi_plugin_sdk::services::{ServiceEvent, send_line};
use serde_json::{Value, json};

/// Longest anything here may take on a busy machine.
pub const LONGEST: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_millis(20);

pub fn wait_until(what: &str, mut look: impl FnMut() -> bool) {
    let start = Instant::now();
    while !look() {
        assert!(start.elapsed() < LONGEST, "{what}");
        std::thread::sleep(LOOK_EVERY);
    }
}

/// The socket of Ruvi's service.
pub struct Service {
    pub path: PathBuf,
    pub listener: UnixListener,
}

impl Service {
    pub fn new(dir: &Path) -> Self {
        let path = dir.join("services.sock");
        let listener = UnixListener::bind(&path).unwrap();
        Self { path, listener }
    }

    /// Runs `command`, a daemon, and waits until it takes connections.
    pub fn start(&self, command: &mut Command) -> Daemon {
        let process = command.env(SERVICES_ENV, &self.path).spawn().unwrap();
        // One that ran here before may have left connections.
        let service = loop {
            let (service, _) = self.listener.accept().unwrap();
            let peer = socket_peercred(&service).unwrap().pid;
            if peer == Pid::from_child(&process) {
                break service;
            }
        };
        service.set_read_timeout(Some(LONGEST)).unwrap();
        let mut line = String::new();
        BufReader::new(&service).read_line(&mut line).unwrap();
        assert_eq!(line, "{\"method\":\"connections/take\"}\n");
        Daemon { process, service }
    }
}

/// A daemon, killed when the test ends, and the socket it takes connections
/// with.
pub struct Daemon {
    pub process: Child,
    pub service: UnixStream,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Daemon {
    /// Passes a connection and gives the client's end.
    pub fn connect(&self) -> UnixStream {
        let (client, passed) = UnixStream::pair().unwrap();
        client.set_read_timeout(Some(LONGEST)).unwrap();
        send_line(&self.service, &ServiceEvent::Connection, &[passed.as_fd()]).unwrap();
        client
    }

    pub fn runs(&mut self) -> bool {
        self.process.try_wait().unwrap().is_none()
    }

    pub fn assert_ends_well(&mut self) {
        wait_until("the daemon still runs", || !self.runs());
        assert!(self.process.wait().unwrap().success());
    }

    /// Waits until the daemon takes no more connections.
    pub fn wait_for_close(&self) {
        let left = (&self.service).read(&mut [0]).unwrap();
        assert_eq!(left, 0);
    }
}

pub fn ask(mut client: &UnixStream, method: &str, params: &Value) -> Value {
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    writeln!(client, "{request}").unwrap();
    let mut line = String::new();
    BufReader::new(client).read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}
