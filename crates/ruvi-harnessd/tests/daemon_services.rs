//! The real `ruvi-harnessd` process with connections that Ruvi's service
//! opened and checked (decision `0082`). The test plays Ruvi's service.
#![cfg(target_os = "linux")]

use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, IoSlice, Read, Write};
use std::mem::MaybeUninit;
use std::net::Shutdown;
use std::os::fd::AsFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
use rustix::process::{Pid, Resource, Rlimit, getrlimit, prlimit};
use serde_json::{Value, json};
use tempfile::TempDir;

/// Names the socket of Ruvi's service.
const RUVI_SERVICES: &str = "RUVI_SERVICES";
/// Longest anything here may take on a busy machine.
const LONGEST: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_millis(20);
/// How `/proc/net/unix` marks a socket that listens.
const LISTENS: &str = "00010000";
/// Most clients at once.
const MOST_CLIENTS: usize = 64;
const HELD_CLIENTS: usize = 16;
/// Room for small things, but not for a thread, which takes 2 MiB.
const LESS_THAN_A_STACK: u64 = 512 * 1024;
const RESTARTING: i64 = -32009;

struct Home {
    tmp: TempDir,
    listener: UnixListener,
}

/// A daemon, killed when the test ends, and the socket it took connections
/// with.
struct Daemon {
    process: Child,
    service: UnixStream,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Home {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let listener = UnixListener::bind(tmp.path().join("services.sock")).unwrap();
        Self { tmp, listener }
    }

    fn data(&self) -> PathBuf {
        self.tmp.path().join("data")
    }

    fn command(&self, services: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ruvi-harnessd"));
        command
            .env(RUVI_SERVICES, services)
            .args(args)
            .arg("--data-dir")
            .arg(self.data())
            .arg("--config")
            .arg(self.tmp.path().join("config.toml"))
            .stdin(Stdio::null());
        command
    }

    /// Starts a daemon and waits until it takes connections.
    fn start(&self, args: &[&str]) -> Daemon {
        let services = self.tmp.path().join("services.sock");
        self.taken_by(self.command(&services, args).spawn().unwrap())
    }

    /// Waits until the daemon `process` takes connections.
    fn taken_by(&self, process: Child) -> Daemon {
        let (service, _) = self.listener.accept().unwrap();
        service.set_read_timeout(Some(LONGEST)).unwrap();
        let mut line = String::new();
        BufReader::new(&service).read_line(&mut line).unwrap();
        assert_eq!(line, "{\"method\":\"connections/take\"}\n");
        Daemon { process, service }
    }

    /// What a daemon that must not run says.
    fn refused(&self, services: &Path, args: &[&str]) -> String {
        let Output { status, stderr, .. } = self.command(services, args).output().unwrap();
        assert!(!status.success());
        assert!(!self.data().join("daemon.sock").exists());
        String::from_utf8(stderr).unwrap()
    }
}

impl Daemon {
    /// Passes a connection and gives the client's end.
    fn connect(&self) -> UnixStream {
        let (client, passed) = UnixStream::pair().unwrap();
        client.set_read_timeout(Some(LONGEST)).unwrap();
        let fds = [passed.as_fd()];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut beside = SendAncillaryBuffer::new(&mut space);
        assert!(beside.push(SendAncillaryMessage::ScmRights(&fds)));
        let line = [IoSlice::new(b"{\"method\":\"connection\"}\n")];
        sendmsg(&self.service, &line, &mut beside, SendFlags::empty()).unwrap();
        client
    }

    fn call(&self, method: &str) -> Value {
        ask(&self.connect(), method)
    }

    fn runs(&mut self) -> bool {
        self.process.try_wait().unwrap().is_none()
    }

    fn assert_ends_well(&mut self) {
        let start = Instant::now();
        while self.runs() {
            assert!(start.elapsed() < LONGEST, "the daemon still runs");
            std::thread::sleep(LOOK_EVERY);
        }
        assert!(self.process.wait().unwrap().success());
    }

    /// Waits until the daemon takes no more connections.
    fn wait_for_close(&self) {
        let left = (&self.service).read(&mut [0]).unwrap();
        assert_eq!(left, 0);
    }
}

fn ask(mut client: &UnixStream, method: &str) -> Value {
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": {} });
    writeln!(client, "{request}").unwrap();
    let mut line = String::new();
    BufReader::new(client).read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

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
    assert!(!home.data().join("daemon.sock").exists());
}

/// Listening by itself instead would let in who was never checked.
#[test]
fn without_the_service_it_names_it_ends_and_never_listens() {
    let home = Home::new();
    let missing = home.tmp.path().join("missing.sock");
    assert!(home.refused(&missing, &[]).contains(RUVI_SERVICES));
    assert!(home.refused(Path::new(""), &[]).contains(RUVI_SERVICES));

    let own = home.tmp.path().join("own.sock");
    let services = home.tmp.path().join("services.sock");
    let said = home.refused(&services, &["--socket", own.to_str().unwrap()]);
    assert!(said.contains("--socket"), "{said}");
    assert!(!own.exists());
}

#[test]
fn an_unused_daemon_ends_after_the_last_ruvi() {
    let home = Home::new();
    let mut daemon = home.start(&["--exit-when-unused"]);
    let ruvi = daemon.connect();
    let answer = ask(&ruvi, "daemon/attach");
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
    ask(&ruvi, "daemon/attach");
    assert_eq!(daemon.call("daemon/retire")["result"]["waitingFor"], 0);
    daemon.wait_for_close();

    let late: Vec<_> = (0..8).map(|_| daemon.connect()).collect();
    daemon.service.shutdown(Shutdown::Both).unwrap();
    for client in late {
        assert_eq!(ask(&client, "agent/prompt")["error"]["code"], RESTARTING);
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
    // Once it answers, it has read what it needs. Kept open, so that nothing
    // closes while its files are counted.
    let first = daemon.connect();
    ask(&first, "daemon/ping");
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
        assert!(!answered, "the limit was not reached");
    };
    let open = fs::read_dir(format!("/proc/{}/fd", daemon.process.id())).unwrap();
    full(Resource::Nofile, open.count() as u64);

    // A new thread needs a stack: first the ones left over are used up.
    let _held: Vec<_> = (0..HELD_CLIENTS)
        .map(|_| {
            let client = daemon.connect();
            ask(&client, "daemon/ping");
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
    let services = home.tmp.path().join("services.sock");
    let full = fs::File::options().write(true).open("/dev/full").unwrap();
    let process = home.command(&services, &[]).stderr(full).spawn().unwrap();
    let mut daemon = home.taken_by(process);
    let clients: Vec<_> = (0..MOST_CLIENTS + 10).map(|_| daemon.connect()).collect();
    drop(clients);
    let start = Instant::now();
    while !answers(&daemon.connect()) {
        assert!(start.elapsed() < LONGEST, "it stopped answering");
        std::thread::sleep(LOOK_EVERY);
    }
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
    let services = home.tmp.path().join("services.sock");
    let mut process = home.command(&services, &[]).spawn().unwrap();
    drop(home.listener.accept().unwrap());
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
    assert_eq!(ask(&late, "daemon/attach")["error"]["code"], RESTARTING);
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
