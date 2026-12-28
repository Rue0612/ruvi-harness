//! The real `ruvi-harnessd` process with connections that Ruvi's service
//! opened and checked (decision `0082`). The test plays Ruvi's service.
#![cfg(target_os = "linux")]

use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Resource, Rlimit, getrlimit, prlimit};
use ruvi_harness_sandbox::SERVICES_ENV;
use serde_json::{Value, json};

use home::Home;
use played_service::{ask, wait_until};

#[path = "played_service/home.rs"]
mod home;
mod played_service;

/// How `/proc/net/unix` marks a socket that listens.
const LISTENS: &str = "00010000";
/// Most clients at once.
const MOST_CLIENTS: usize = 64;
const HELD_CLIENTS: usize = 16;
/// Room for small things, but not for a thread, which takes 2 MiB.
const LESS_THAN_A_STACK: u64 = 512 * 1024;
const RESTARTING: i64 = -32009;

/// Whether a client gets an answer, and not only its end.
fn answers(mut client: &UnixStream) -> bool {
    let _ = writeln!(client, "{{\"id\":1,\"method\":\"daemon/ping\"}}");
    client.read(&mut [0]).is_ok_and(|read| read > 0)
}

/// The address space of the process `pid`, in bytes.
fn memory(pid: u32) -> u64 {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let line = status.lines().find(|line| line.starts_with("VmSize:"));
    let kib = line.unwrap().split_whitespace().nth(1).unwrap();
    kib.parse::<u64>().unwrap() * 1024
}

/// How many sockets of the process `pid` listen.
fn listening(pid: u32) -> usize {
    let open: HashSet<String> = fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .filter_map(|fd| fs::read_link(fd.unwrap().path()).ok())
        .filter_map(|to| {
            let inode = to.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?;
            Some(inode.to_owned())
        })
        .collect();
    let unix = fs::read_to_string("/proc/net/unix").unwrap();
    let ours = unix.lines().filter(|line| {
        let mut fields = line.split_whitespace().skip(3);
        let listens = fields.next() == Some(LISTENS);
        listens && fields.nth(2).is_some_and(|inode| open.contains(inode))
    });
    ours.count()
}

#[test]
fn it_answers_what_is_passed_and_listens_nowhere() {
    let home = Home::new();
    let daemon = home.start(&[]);
    assert_eq!(daemon.call("daemon/ping")["error"], Value::Null);
    assert!(listening(std::process::id()) > 0, "the test itself listens");
    assert_eq!(listening(daemon.process.id()), 0);
}

/// What a daemon that must not run says.
fn refused(command: &mut Command) -> String {
    let Output { status, stderr, .. } = command.output().unwrap();
    assert!(!status.success());
    String::from_utf8(stderr).unwrap()
}

/// Listening by itself instead would let in who was never checked.
#[test]
fn without_ruvis_service_it_ends_and_never_listens() {
    let home = Home::new();
    assert!(refused(&mut home.command(&[])).contains("only Ruvi starts it"));
    for services in [&home.tmp.path().join("missing.sock"), Path::new("")] {
        let mut command = home.command(&[]);
        let said = refused(command.env(SERVICES_ENV, services));
        assert!(said.contains(SERVICES_ENV), "{said}");
    }
    assert!(!home.data().exists());
}

#[test]
fn an_unused_daemon_ends_after_the_last_ruvi() {
    let home = Home::new();
    let mut daemon = home.start(&["--exit-when-unused"]);
    let ruvi = daemon.connect();
    let answer = ask(&ruvi, "daemon/attach", &json!({}));
    assert_eq!(answer["result"]["version"], env!("CARGO_PKG_VERSION"));
    // Longer than an unused one stays.
    std::thread::sleep(Duration::from_secs(35));
    assert!(daemon.runs(), "a Ruvi is open");

    drop(ruvi);
    let closed = Instant::now();
    daemon.wait_for_close();
    assert!(closed.elapsed() > Duration::from_secs(20), "too soon");
    daemon.service.shutdown(Shutdown::Both).unwrap();
    daemon.assert_ends_well();
}

/// A client that Ruvi's service let in at the last moment hears that nothing
/// was done, so it asks the next daemon.
#[test]
fn a_retire_answers_who_comes_late_and_leaves_the_data_free() {
    let home = Home::new();
    let mut daemon = home.start(&[]);
    let mut ruvi = daemon.connect();
    ask(&ruvi, "daemon/attach", &json!({}));
    assert_eq!(daemon.call("daemon/retire")["result"]["waitingFor"], 0);
    daemon.wait_for_close();

    let late: Vec<_> = (0..8).map(|_| daemon.connect()).collect();
    daemon.service.shutdown(Shutdown::Both).unwrap();
    for client in late {
        assert_eq!(
            ask(&client, "agent/prompt", &json!({}))["error"]["code"],
            RESTARTING
        );
    }
    daemon.assert_ends_well();
    assert_eq!(ruvi.read(&mut [0]).unwrap(), 0, "the open Ruvi hears it");

    let next = home.start(&[]);
    assert_eq!(next.call("daemon/ping")["error"], Value::Null);
}

/// A machine or a sandbox with nothing left to give costs one client its
/// connection, never the daemon or its other clients.
#[test]
fn it_goes_on_when_the_system_has_no_room_for_a_client() {
    let home = Home::new();
    let mut daemon = home.start(&[]);
    // Once it answers, it has read what it needs.
    daemon.call("daemon/ping");
    let pid = Pid::from_child(&daemon.process);
    let full = |limit, soft| {
        let before = getrlimit(limit);
        let tight = Rlimit {
            current: Some(soft),
            maximum: before.maximum,
        };
        prlimit(Some(pid), limit, tight).unwrap();
        let answered = answers(&daemon.connect());
        prlimit(Some(pid), limit, before).unwrap();
        assert!(!answered, "{limit:?} was not reached");
    };
    // What is open stays open, and nothing more can be opened.
    full(Resource::Nofile, 0);

    // A new thread needs a stack: first the ones left over are used up.
    let _held: Vec<_> = (0..HELD_CLIENTS)
        .map(|_| {
            let client = daemon.connect();
            ask(&client, "daemon/ping", &json!({}));
            client
        })
        .collect();
    full(
        Resource::As,
        memory(daemon.process.id()) + LESS_THAN_A_STACK,
    );
    assert_eq!(daemon.call("daemon/ping")["error"], Value::Null);
    assert!(daemon.runs());
}

/// A full disk under its log must not end the daemon, or keep it.
#[test]
fn it_goes_on_and_ends_without_a_log() {
    let home = Home::new();
    let full = fs::File::options().write(true).open("/dev/full").unwrap();
    let mut daemon = home.service.start(home.command(&[]).stderr(full));
    let clients: Vec<_> = (0..MOST_CLIENTS + 10).map(|_| daemon.connect()).collect();
    drop(clients);
    wait_until("it stopped answering", || answers(&daemon.connect()));
    daemon.service.shutdown(Shutdown::Write).unwrap();
    daemon.assert_ends_well();
}

/// The teams that go on after a restart are only told once.
#[test]
fn it_keeps_a_restart_when_ruvis_service_is_gone_too_early() {
    let home = Home::new();
    fs::create_dir(home.data()).unwrap();
    fs::set_permissions(home.data(), fs::Permissions::from_mode(0o700)).unwrap();
    let restart = home.data().join("restart.json");
    fs::write(&restart, "{\"at\":0}").unwrap();
    // Held, so the daemon waits before it takes.
    let lock = fs::File::open(home.data()).unwrap();
    lock.lock().unwrap();
    let mut command = home.command(&[]);
    let mut process = command
        .env(SERVICES_ENV, &home.service.path)
        .spawn()
        .unwrap();
    drop(home.service.listener.accept().unwrap());
    lock.unlock().unwrap();
    assert!(!process.wait().unwrap().success());
    assert!(restart.exists());
}

/// It hears the end by its connection, so it keeps that open.
#[test]
fn a_window_that_opens_too_late_does_not_hold_the_end_up() {
    let home = Home::new();
    let mut daemon = home.start(&[]);
    daemon.call("daemon/stop");
    daemon.wait_for_close();
    let mut late = daemon.connect();
    daemon.service.shutdown(Shutdown::Both).unwrap();
    let closed = Instant::now();
    assert_eq!(
        ask(&late, "daemon/attach", &json!({}))["error"]["code"],
        RESTARTING
    );
    assert_eq!(late.read(&mut [0]).unwrap(), 0);
    daemon.assert_ends_well();
    assert!(closed.elapsed() < Duration::from_secs(3));
}

/// While it leaves it still writes, so nobody may use up its files.
#[test]
fn only_so_many_windows_that_opened_too_late_are_kept() {
    let home = Home::new();
    let daemon = home.start(&[]);
    daemon.call("daemon/stop");
    daemon.wait_for_close();
    let late: Vec<_> = (0..MOST_CLIENTS + 10).map(|_| daemon.connect()).collect();
    let kept = late.iter().filter(|client| {
        let mut client: &UnixStream = client;
        let _ = writeln!(client, "{{\"id\":1,\"method\":\"daemon/attach\"}}");
        client.read(&mut [0]).is_ok_and(|read| read > 0)
    });
    assert!(kept.count() <= MOST_CLIENTS);
}

#[test]
fn it_ends_when_ruvis_service_closes() {
    let home = Home::new();
    let mut daemon = home.start(&[]);
    daemon.service.shutdown(Shutdown::Write).unwrap();
    daemon.assert_ends_well();
}

/// Ruvi's service may be stuck: the daemon ends anyway.
#[test]
fn it_ends_when_ruvis_service_never_closes() {
    let home = Home::new();
    let mut daemon = home.start(&[]);
    daemon.call("daemon/stop");
    daemon.assert_ends_well();
}
