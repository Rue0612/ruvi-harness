//! What a command of an agent has for itself: a `/tmp` where it runs programs
//! and creates sockets, and a loopback. Nobody else is behind either of them
//! (decision `0088`).
#![cfg(target_os = "linux")]

mod service;
mod zone_c;

use std::fs;
use std::net::TcpListener;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::DEFAULT_CONSOLE_TIMEOUT;
use ruvi_harnessd::agent_shell_cargo_zone::ZoneCCargo;
use ruvi_harnessd::agent_zone_c::ConsoleRun;
use ruvi_harnessd::worktrees::AgentGit;
use zone_c::{Leases, zone};

const PYTHON: &str = "python3";
/// Tries each `kind=address` of its arguments, and says how it went.
const REACH: &str = r#"
import errno, socket, sys
for target in sys.argv[1:]:
    kind, address = target.split("=")
    if kind == "tcp": family, address = socket.AF_INET, ("127.0.0.1", int(address))
    else: family = socket.AF_UNIX
    if kind == "abstract": address = "\0" + address
    try:
        socket.socket(family).connect(address)
        print(kind, "reached")
    except OSError as e: print(kind, errno.errorcode[e.errno])
"#;
/// What the tests of a project do: talk to themselves over sockets and TCP,
/// and run a program they just wrote.
const TALKS_TO_ITSELF: &str = r##"
import os, socket, subprocess, tempfile
def talk(kind, address):
    server = socket.socket(kind); server.bind(address); server.listen()
    client = socket.socket(kind); client.connect(server.getsockname())
    server.accept()[0].sendall(b"heard"); print(client.recv(5).decode())
where = tempfile.mkdtemp()
talk(socket.AF_UNIX, where + "/" + "s" * 60)
talk(socket.AF_INET, ("127.0.0.1", 0))
program = where + "/program"
with open(program, "w") as f: f.write("#!/bin/sh\necho ran\n")
os.chmod(program, 0o755)
print(subprocess.check_output([program]).decode(), end="")
"##;
/// Listens in every way, says so in the worktree, and waits to be let go.
const LISTENS: &str = r#"
import os, socket, subprocess, sys, time
def listen(kind, address):
    server = socket.socket(kind); server.bind(address); server.listen(); return server
tcp = listen(socket.AF_INET, ("127.0.0.1", 0))
kept = [listen(socket.AF_UNIX, "/tmp/s"), listen(socket.AF_UNIX, "\0first")]
port = tcp.getsockname()[1]
targets = [f"tcp={port}", "unix=/tmp/s", "abstract=first"]
subprocess.check_call([sys.executable, "reach.py", *targets])
with open("port.new", "w") as f: f.write(str(port))
os.rename("port.new", "port")
while not os.path.exists("stop"): time.sleep(0.02)
"#;
/// The most that the first command takes to listen.
const LONG: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(20);

struct Fixture {
    tmp: tempfile::TempDir,
    console: ZoneCCargo,
    /// Another one for the same directories, as proofs and mutants have.
    other: ZoneCCargo,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let worktree = tmp.path().join("worktree");
    fs::create_dir(&worktree).unwrap();
    let scripts = [
        ("reach.py", REACH),
        ("talk.py", TALKS_TO_ITSELF),
        ("listen.py", LISTENS),
    ];
    for (name, script) in scripts {
        fs::write(worktree.join(name), script).unwrap();
    }
    let agent_dir = tmp.path().join("agent");
    let git = AgentGit::new(tmp.path().join("git"));
    let console = || ZoneCCargo {
        zone: zone(&worktree, &git, &agent_dir, &Arc::new(Leases::default())),
        target_dir: agent_dir.join("target"),
        home: None,
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        incremental: false,
    };
    Fixture {
        console: console(),
        other: console(),
        tmp,
    }
}

impl Fixture {
    fn path(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }

    fn run(&self, command: &str) -> ConsoleRun {
        run(&self.console, command)
    }

    /// How many of `targets` a command of `console` reaches.
    fn reached(console: &ZoneCCargo, targets: &[String]) -> usize {
        let run = run(console, &format!("{PYTHON} reach.py {}", targets.join(" ")));
        assert_eq!(run.stdout.lines().count(), targets.len(), "{run:?}");
        run.stdout.matches("reached").count()
    }

    /// Nothing of its commands is left.
    fn is_clean(&self) -> bool {
        let mut left = fs::read_dir(self.path("agent/console")).unwrap();
        left.next().is_none()
    }
}

fn run(console: &ZoneCCargo, command: &str) -> ConsoleRun {
    let args = ["-c".to_owned(), command.to_owned()];
    console.run_program("bash", &args, &[]).unwrap()
}

/// How many of `targets` a program without a sandbox reaches.
fn reached_outside(worktree: &Path, targets: &[String]) -> usize {
    let mut program = Command::new(PYTHON);
    program.current_dir(worktree).arg("reach.py").args(targets);
    let out = program.output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .matches("reached")
        .count()
}

#[test]
fn a_command_talks_to_itself_and_runs_what_it_wrote() {
    if !service::is_there("shell_zone_own") {
        return;
    }
    let fx = fixture();
    let run = fx.run("python3 talk.py");
    assert_eq!(run.stdout, "heard\nheard\nran\n", "{run:?}");
    assert!(fx.is_clean(), "the sockets go with the command");
}

/// Sockets go in its `/tmp` and nowhere else, and it has no other network.
#[test]
fn it_listens_only_in_its_own_tmp() {
    if !service::is_there("shell_zone_own") {
        return;
    }
    let fx = fixture();
    for place in ["s", "../agent/target/s"] {
        let bind = format!("import socket; socket.socket(socket.AF_UNIX).bind('{place}')");
        let run = fx.run(&format!("{PYTHON} -c \"{bind}\""));
        assert!(run.stderr.contains("Permission denied"), "{run:?}");
    }
    // An address of documentation, which no computer has.
    let far = "import socket; socket.socket().connect(('192.0.2.1', 80))";
    let run = fx.run(&format!("{PYTHON} -c \"{far}\""));
    assert!(run.stderr.contains("Network is unreachable"), "{run:?}");
}

/// A program without a sandbox reaches all of these, a command none.
#[test]
fn it_reaches_nobody_on_the_computer() {
    if !service::is_there("shell_zone_own") {
        return;
    }
    let fx = fixture();
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let name = format!("ruvi-harness-test-{}", std::process::id());
    let address = SocketAddr::from_abstract_name(&name).unwrap();
    let _abstract = UnixListener::bind_addr(&address).unwrap();
    let real_tmp = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
    let socket = real_tmp.path().join("s");
    let _unix = UnixListener::bind(&socket).unwrap();
    let targets = [
        format!("tcp={}", tcp.local_addr().unwrap().port()),
        format!("unix={}", socket.display()),
        format!("abstract={name}"),
    ];
    assert_eq!(reached_outside(&fx.path("worktree"), &targets), 3);
    assert_eq!(Fixture::reached(&fx.console, &targets), 0);
}

/// Two commands of one agent at once: the first reaches itself in all three
/// ways, the second reaches it in none. Nor does one of another console that
/// counts its commands from the start again.
#[test]
fn it_reaches_no_other_command() {
    if !service::is_there("shell_zone_own") {
        return;
    }
    let fx = fixture();
    std::thread::scope(|scope| {
        let first = scope.spawn(|| fx.run("python3 listen.py"));
        let port = fx.path("worktree/port");
        let started = Instant::now();
        while !port.exists() && !first.is_finished() && started.elapsed() < LONG {
            std::thread::sleep(POLL);
        }
        let targets = fs::read_to_string(&port).map(|port| {
            [
                format!("tcp={port}"),
                "unix=/tmp/s".to_owned(),
                "abstract=first".to_owned(),
            ]
        });
        let reached = targets.map(|targets| {
            [&fx.console, &fx.other].map(|console| Fixture::reached(console, &targets))
        });
        fs::write(fx.path("worktree/stop"), "").unwrap();
        let run = first.join().unwrap();
        assert_eq!(run.stdout.matches("reached").count(), 3, "{run:?}");
        assert_eq!(reached.unwrap(), [0, 0]);
    });
    assert!(fx.is_clean());
}
