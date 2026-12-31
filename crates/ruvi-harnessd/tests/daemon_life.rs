//! The life of the real `ruvi-harnessd` process (decision `0074`): one for
//! each data directory, and gone once nobody uses it.
#![cfg(target_os = "linux")]

use std::fs;
use std::io::Read;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::SERVICES_ENV;
use serde_json::{Value, json};

use home::Home;
use played_service::ask;

#[path = "played_service/home.rs"]
mod home;
mod played_service;

/// The plugin can write in the data directory, so what it deletes there must
/// not let a second one in.
#[test]
fn a_second_daemon_on_the_same_data_is_refused() {
    let home = Home::new();
    let mut first = home.start(&[]);
    for entry in fs::read_dir(home.data()).unwrap() {
        let entry = entry.unwrap();
        if !entry.file_type().unwrap().is_dir() {
            fs::remove_file(entry.path()).unwrap();
        }
    }
    let mut second = home.command(&[]);
    second.env(SERVICES_ENV, &home.service.path);
    let second = second.output().unwrap();
    assert!(!second.status.success());
    let said = String::from_utf8(second.stderr).unwrap();
    assert!(said.contains("already runs"), "{said}");
    assert!(first.runs());
}

#[test]
fn a_crash_does_not_keep_the_next_daemon_out() {
    let home = Home::new();
    let mut crashed = home.start(&[]);
    crashed.process.kill().unwrap();
    crashed.process.wait().unwrap();
    // It may die after it opened a connection and before it said what for.
    drop(UnixStream::connect(&home.service.path).unwrap());
    let next = home.start(&[]);
    assert_eq!(next.call("daemon/ping")["error"], Value::Null);
}

#[test]
fn a_retire_needs_an_open_ruvi() {
    let home = Home::new();
    let mut daemon = home.start(&[]);
    assert_ne!(daemon.call("daemon/retire")["error"], Value::Null);
    assert!(daemon.runs());
}

#[test]
fn an_unused_daemon_ends_only_when_told_to() {
    let [unused, stays] = [(); 2].map(|()| Home::new());
    let start = Instant::now();
    let mut unused_daemon = unused.start(&["--exit-when-unused"]);
    let mut staying_daemon = stays.start(&[]);
    unused_daemon.wait_for_close();
    assert!(start.elapsed() > Duration::from_secs(20), "too soon");
    // The other started a moment later.
    std::thread::sleep(Duration::from_secs(5));
    assert!(staying_daemon.runs());
    let _ = unused_daemon.service.shutdown(std::net::Shutdown::Both);
    unused_daemon.assert_ends_well();
}

#[test]
fn an_open_ruvi_hears_the_end() {
    let home = Home::new();
    let mut daemon = home.start(&[]);
    let mut ruvi = daemon.connect();
    let answer = ask(&ruvi, "daemon/attach", &json!({}));
    assert_eq!(answer["result"]["version"], env!("CARGO_PKG_VERSION"));
    daemon.call("daemon/stop");
    daemon.assert_ends_well();
    assert_eq!(ruvi.read(&mut [0]).unwrap(), 0);
}

/// The plugin restarts the daemon when its own settings changed, and never
/// because of a theme or of a file that the next one could not read.
#[test]
fn the_status_tells_what_changed_on_disk() {
    let home = Home::new();
    let daemon = home.start(&[]);
    let status = || daemon.call("daemon/status")["result"].take();
    let now = status();
    assert_eq!(now["configChanged"], false);
    assert_eq!(now["configError"], Value::Null);
    assert!(now["indexer"].is_boolean());
    assert_eq!(now["retiring"], false);
    assert_eq!(now["waitingFor"], Value::Null);

    fs::write(home.config(), "theme = \"other\"\n").unwrap();
    assert_eq!(status()["configChanged"], false);

    let changed = "[plugin.ruvi-harness.config]\nmax_global_agents = 2\n";
    fs::write(home.config(), changed).unwrap();
    assert_eq!(status()["configChanged"], true);

    fs::write(home.config(), "[plugin.ruvi-harness.config]\nno_such = 2\n").unwrap();
    let now = status();
    assert_eq!(now["configChanged"], false);
    assert!(now["configError"].as_str().unwrap().contains("no_such"));
}
