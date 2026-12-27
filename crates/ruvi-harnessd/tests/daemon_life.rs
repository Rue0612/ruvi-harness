//! The life of the real `ruvi-harnessd` process (decision `0074`): one for
//! each data directory, stopped on request, and gone once nobody uses it.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::private_fs;
use ruvi_harnessd::client::{ClientError, DaemonClient};
use ruvi_harnessd::daemon_lock::DaemonLock;
use serde_json::{Value, json};
use tempfile::TempDir;

/// Longest anything here may take on a busy machine.
const LONGEST: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_millis(20);
/// Daemons started at the same moment, and how often.
const TOGETHER: usize = 4;
const ROUNDS: usize = 10;

/// A data directory and how to start daemons on it.
struct Home {
    tmp: TempDir,
}

/// A daemon that is killed when the test ends.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Daemon {
    fn wait(&mut self) -> ExitStatus {
        wait_until("the daemon still runs", || self.0.try_wait().unwrap())
    }

    fn runs(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

fn wait_until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(start.elapsed() < LONGEST, "{what}");
        thread::sleep(LOOK_EVERY);
    }
}

impl Home {
    fn new() -> Self {
        Self {
            tmp: tempfile::tempdir().unwrap(),
        }
    }

    fn data(&self) -> PathBuf {
        self.tmp.path().join("data")
    }

    fn socket(&self) -> PathBuf {
        self.data().join("daemon.sock")
    }

    fn config(&self) -> PathBuf {
        self.tmp.path().join("config.toml")
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ruvi-harnessd"));
        command
            .args(args)
            .arg("--data-dir")
            .arg(self.data())
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    fn spawn(&self, args: &[&str]) -> Daemon {
        let mut command = self.command(args);
        command.arg("--config").arg(self.config());
        Daemon(command.spawn().unwrap())
    }

    /// Starts a daemon that answers.
    fn start(&self, args: &[&str]) -> Daemon {
        let daemon = self.spawn(args);
        wait_until("the daemon never answers", || self.call("daemon/ping").ok());
        daemon
    }

    fn call(&self, method: &str) -> Result<Value, ClientError> {
        DaemonClient::new(self.socket()).call(method, &json!({}))
    }

    fn status(&self) -> Value {
        self.call("daemon/status").unwrap()
    }

    /// Opens a Ruvi: a connection that attached.
    fn attach(&self) -> UnixStream {
        let mut stream = UnixStream::connect(self.socket()).unwrap();
        let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "daemon/attach", "params": {} });
        writeln!(stream, "{request}").unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(answer["result"]["version"], env!("CARGO_PKG_VERSION"));
        stream
    }

    /// Deletes every file that the daemon has there.
    fn delete_files(&self) {
        for entry in std::fs::read_dir(self.data()).unwrap() {
            let entry = entry.unwrap();
            if !entry.file_type().unwrap().is_dir() {
                std::fs::remove_file(entry.path()).unwrap();
            }
        }
    }

    fn stop(&self) -> bool {
        self.command(&["stop"]).status().unwrap().success()
    }
}

#[test]
fn of_daemons_started_together_only_one_stays() {
    for round in 0..ROUNDS {
        let home = Home::new();
        // What a crash leaves: each of them wants to take its place.
        private_fs::ensure_private_dir(&home.data()).unwrap();
        drop(UnixListener::bind(home.socket()).unwrap());
        let mut daemons: Vec<Daemon> = (0..TOGETHER).map(|_| home.spawn(&[])).collect();
        wait_until("they don't settle", || {
            let running = daemons.iter_mut().filter_map(|d| d.runs().then_some(()));
            (running.count() == 1).then_some(())
        });
        assert!(home.call("daemon/ping").is_ok(), "round {round}");
        for daemon in &mut daemons {
            if !daemon.runs() {
                assert!(!daemon.wait().success(), "the others say why they end");
            }
        }
    }
}

/// Another socket is no way around: the data is the same.
#[test]
fn a_second_daemon_on_the_same_data_is_refused_with_another_socket() {
    let home = Home::new();
    let mut first = home.start(&[]);
    let other = home.tmp.path().join("other").join("daemon.sock");
    let mut second = home.spawn(&["--socket", other.to_str().unwrap()]);
    assert!(!second.wait().success());
    assert!(!other.exists());
    assert!(first.runs());
}

#[test]
fn a_crash_does_not_keep_the_next_daemon_out() {
    let home = Home::new();
    let mut crashed = home.start(&[]);
    crashed.0.kill().unwrap();
    crashed.wait();
    assert!(home.socket().exists(), "a crash leaves the socket behind");
    home.start(&[]);
}

#[test]
fn stop_ends_the_daemon_and_the_next_starts_at_once() {
    let home = Home::new();
    let mut daemon = home.start(&[]);
    assert!(home.stop());
    assert!(!home.socket().exists());
    assert!(daemon.wait().success());
    home.start(&[]);
}

#[test]
fn stop_is_fine_without_a_daemon_and_makes_nothing() {
    let home = Home::new();
    assert!(home.stop());
    assert!(!home.data().exists());

    let mut crashed = home.start(&[]);
    crashed.0.kill().unwrap();
    crashed.wait();
    assert!(home.stop());
}

/// A daemon that just started has its lock before its socket.
#[test]
fn stop_also_ends_a_daemon_that_is_starting() {
    for _ in 0..ROUNDS {
        let home = Home::new();
        let mut daemon = home.spawn(&[]);
        wait_until("no lock", || {
            let free = DaemonLock::is_free(&home.data()).unwrap();
            (!free).then_some(())
        });
        assert!(home.stop());
        // It took the lock before or after the stop looked, never between.
        if daemon.runs() {
            wait_until("the daemon never answers", || home.call("daemon/ping").ok());
            assert!(home.stop());
        }
        daemon.wait();
    }
}

/// The plugin can write in the data directory, so what it deletes there must
/// not hide a daemon that runs.
#[test]
fn no_deleted_file_hides_the_daemon() {
    let home = Home::new();
    let mut daemon = home.start(&[]);
    home.delete_files();
    assert!(home.stop());
    assert!(!daemon.runs(), "stop said that it ended");
}

/// Nobody can reach it any more, so it must not stay behind.
#[test]
fn a_daemon_whose_socket_was_replaced_ends() {
    let home = Home::new();
    let mut daemon = home.start(&[]);
    std::fs::remove_file(home.socket()).unwrap();
    let _other = UnixListener::bind(home.socket()).unwrap();
    assert!(daemon.wait().success());
    assert!(home.socket().exists(), "it is not the daemon's to delete");
}

/// It ends also when it can't say why.
#[cfg(target_os = "linux")]
#[test]
fn a_daemon_without_a_log_ends_when_its_socket_is_gone() {
    let home = Home::new();
    let full = std::fs::File::options().write(true).open("/dev/full");
    let mut command = home.command(&[]);
    command.arg("--config").arg(home.config());
    let mut daemon = Daemon(command.stderr(full.unwrap()).spawn().unwrap());
    wait_until("the daemon never answers", || home.call("daemon/ping").ok());
    std::fs::remove_file(home.socket()).unwrap();
    assert!(daemon.wait().success());
}

/// Only one has the data, also when the files of the first are gone.
#[test]
fn a_second_daemon_waits_for_one_whose_files_are_gone() {
    let home = Home::new();
    let mut first = home.start(&[]);
    home.delete_files();
    let _second = home.start(&[]);
    assert!(!first.runs(), "both have the data");
}

#[test]
fn a_retire_needs_an_open_ruvi_and_ends_an_idle_daemon() {
    let home = Home::new();
    let mut daemon = home.start(&[]);
    assert!(home.call("daemon/retire").is_err());
    assert!(daemon.runs());

    let mut ruvi = home.attach();
    let answer = home.call("daemon/retire").unwrap();
    assert_eq!(answer["waitingFor"], 0);
    assert!(daemon.wait().success());
    let left = std::io::Read::read(&mut ruvi, &mut [0; 1]).unwrap();
    assert_eq!(left, 0, "the open Ruvi hears that the daemon ended");
    home.start(&[]);
}

#[test]
fn an_unused_daemon_ends_only_when_told_to() {
    let [unused, by_hand, used] = [(); 3].map(|()| Home::new());
    let start = Instant::now();
    let mut unused_daemon = unused.start(&["--exit-when-unused"]);
    let mut by_hand_daemon = by_hand.start(&[]);
    let mut used_daemon = used.start(&["--exit-when-unused"]);
    let ruvi = used.attach();
    assert!(unused_daemon.wait().success());
    assert!(start.elapsed() > Duration::from_secs(20), "too soon");
    assert!(!unused.socket().exists());
    // The others started a moment later.
    thread::sleep(Duration::from_secs(5));
    assert!(by_hand_daemon.runs(), "started by hand, it stays");
    assert!(used_daemon.runs(), "a Ruvi is open");
    drop(ruvi);
    assert!(used_daemon.wait().success());
}

/// The plugin restarts the daemon when its own settings changed, and never
/// because of a theme or of a file that the next one could not read.
#[test]
fn the_status_tells_what_changed_on_disk() {
    let home = Home::new();
    let _daemon = home.start(&[]);
    let status = home.status();
    assert_eq!(status["configChanged"], false);
    assert_eq!(status["configError"], Value::Null);
    assert!(status["indexer"].is_boolean());
    assert_eq!(status["retiring"], false);
    assert_eq!(status["waitingFor"], Value::Null);

    std::fs::write(home.config(), "theme = \"other\"\n").unwrap();
    assert_eq!(home.status()["configChanged"], false);

    let changed = "[plugin.ruvi-harness.config]\nmax_global_agents = 2\n";
    std::fs::write(home.config(), changed).unwrap();
    assert_eq!(home.status()["configChanged"], true);

    std::fs::write(home.config(), "[plugin.ruvi-harness.config]\nno_such = 2\n").unwrap();
    let status = home.status();
    assert_eq!(status["configChanged"], false);
    assert!(status["configError"].as_str().unwrap().contains("no_such"));
}
