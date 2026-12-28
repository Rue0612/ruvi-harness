//! The harness's side of a sandbox that Ruvi's service makes.
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, exit};
use std::thread;
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::{
    Launch, Network, Output, Pipes, ResourceLimits, Running, SandboxRequest, Sandboxes,
};
use ruvi_plugin_sdk::services::SERVICES_ENV;

mod plain_service;

use plain_service::SIGNAL_EXIT_BASE;

const DAEMON: &str = env!("CARGO_BIN_EXE_ruvi-harnessd");
/// Set for this binary when it asks. The service's socket is a variable of a
/// process, so the tests need one of their own.
const ASKS_ENV: &str = "RUVI_ASKED_SANDBOXES_DIR";
const REFUSED: &str = "forbidden";
const LONGEST: Duration = Duration::from_secs(20);

fn main() -> ExitCode {
    if let Some(dir) = std::env::var_os(ASKS_ENV) {
        let dir = PathBuf::from(dir);
        ends_and_streams(&dir);
        a_kill_ends_it(&dir);
        a_refusal_says_why(&dir);
        the_proxy_is_the_only_port(&dir);
        exit(0);
    }
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("services");
    let listener = UnixListener::bind(&socket).unwrap();
    plain_service::serve(listener, |request| {
        if request.program == REFUSED {
            Err("not yours")
        } else {
            Ok(plain_service::plain(request))
        }
    });
    let status = Command::new(std::env::current_exe().unwrap())
        .env(ASKS_ENV, dir.path())
        .env(SERVICES_ENV, &socket)
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
    println!("asked sandboxes: all is well");
    ExitCode::SUCCESS
}

fn request(dir: &Path, program: &str, args: &[&str]) -> SandboxRequest {
    SandboxRequest {
        program: program.into(),
        args: args.iter().map(Into::into).collect(),
        env: vec![("PATH".into(), std::env::var_os("PATH").unwrap())],
        working_dir: dir.to_path_buf(),
        read: Vec::new(),
        write: Vec::new(),
        execute: Vec::new(),
        mounts: BTreeMap::new(),
        network: Network::None,
        limits: ResourceLimits::default(),
    }
}

fn start(request: SandboxRequest) -> std::io::Result<Running> {
    let place = Sandboxes::new(PathBuf::from(DAEMON));
    assert!(place.available());
    place.sandbox(request).launch(Pipes {
        stdin: true,
        stdout: Output::Pipe,
        stderr: Output::Pipe,
    })
}

fn output(running: &mut Running) -> String {
    let mut text = String::new();
    let stdout = running.stdout.take().unwrap();
    stdout.take(1 << 20).read_to_string(&mut text).unwrap();
    text
}

fn ends_and_streams(dir: &Path) {
    let mut cat = start(request(dir, "sh", &["-c", "cat; exit 3"])).unwrap();
    assert_eq!(cat.try_wait().unwrap(), None);
    cat.stdin.take().unwrap().write_all(b"hello").unwrap();
    assert_eq!(output(&mut cat), "hello");
    assert_eq!(cat.wait().unwrap().code(), Some(3));
    assert_eq!(cat.try_wait().unwrap().unwrap().code(), Some(3));
    cat.kill().unwrap();
}

fn a_kill_ends_it(dir: &Path) {
    let began = Instant::now();
    let mut sleeper = start(request(dir, "sleep", &["600"])).unwrap();
    sleeper.kill().unwrap();
    let killed = SIGNAL_EXIT_BASE + 9;
    assert_eq!(sleeper.wait().unwrap().code(), Some(killed));
    drop(start(request(dir, "sleep", &["600"])).unwrap());
    assert!(began.elapsed() < LONGEST);
}

fn a_refusal_says_why(dir: &Path) {
    let why = start(request(dir, REFUSED, &[])).unwrap_err().to_string();
    assert!(why.contains("not yours"), "{why}");
}

/// The program reaches the proxy through the port it is told, and no other.
fn the_proxy_is_the_only_port(dir: &Path) {
    let socket = dir.join("proxy.sock");
    let proxy = UnixListener::bind(&socket).unwrap();
    thread::spawn(move || {
        for client in proxy.incoming() {
            let _ = client.unwrap().write_all(b"from the proxy");
        }
    });
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = other.local_addr().unwrap().port();
    let script = format!(
        "p=${{HTTP_PROXY##*:}}; exec 3<>/dev/tcp/127.0.0.1/$p && head -c 14 <&3; \
         (exec 4<>/dev/tcp/127.0.0.1/{port}) 2>/dev/null && echo ' and another'"
    );
    let mut request = request(dir, "bash", &["-c", &script]);
    request.network = Network::Proxy {
        socket,
        callback: None,
    };
    let mut running = start(request).unwrap();
    assert_eq!(output(&mut running), "from the proxy");
}
