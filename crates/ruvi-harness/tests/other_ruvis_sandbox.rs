//! Two plugins, each in a sandbox of its own as Ruvi starts them, tell each
//! other what waits. Needs `bwrap`, so it runs in CI.

#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use serde_json::{Value, json};

const HARNESS: &str = env!("CARGO_BIN_EXE_ruvi-harness");
/// More than a message takes.
const LONG: Duration = Duration::from_secs(30);

fn bwrap_works() -> bool {
    let probe = Command::new("bwrap")
        .args(["--unshare-all", "--ro-bind", "/", "/", "true"])
        .status();
    probe.is_ok_and(|status| status.success())
}

/// A plugin in its sandbox.
struct Plugin {
    child: Child,
    stdin: ChildStdin,
    said: Receiver<Value>,
}

impl Plugin {
    /// Starts it as the Ruvi of `project`: only `data` is shared.
    fn start(data: &Path, project: &str) -> Self {
        let mut child = Command::new("bwrap")
            .args(["--unshare-all", "--die-with-parent", "--ro-bind", "/", "/"])
            .args(["--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"])
            .arg("--bind")
            .args([data, data])
            .args(["--ro-bind", HARNESS, HARNESS, HARNESS])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (tx, said) = channel();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || {
            while let Some(message) = read(&mut out) {
                if tx.send(message).is_err() {
                    return;
                }
            }
        });
        let stdin = child.stdin.take().unwrap();
        let mut plugin = Self { child, stdin, said };
        plugin.send(&json!({ "id": 1, "method": "initialize", "params": {
            "protocolVersion": 1, "ruviVersion": "0.1.0", "name": "ruvi-harness",
            "granted": ["ui", "listen-local"], "dataDir": data, "root": project, "config": {},
            "serviceSocket": data.join(DEFAULT_SOCKET_NAME) } }));
        plugin.send(&json!({ "method": "initialized" }));
        plugin
    }

    fn send(&mut self, message: &Value) {
        let body = message.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.stdin.flush().unwrap();
    }

    /// The place of every line of its next pending list.
    fn pending(&mut self) -> Vec<String> {
        loop {
            let message = self.said.recv_timeout(LONG).expect("a list");
            if let Some(id) = message.get("id").filter(|_| message["method"].is_string()) {
                self.send(&json!({ "id": id, "result": null }));
            }
            if message["method"] == "ui/pending" {
                let items = message["params"]["items"].as_array().unwrap().iter();
                return items
                    .map(|item| item["place"].as_str().unwrap().to_owned())
                    .collect();
            }
        }
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read(out: &mut impl BufRead) -> Option<Value> {
    let mut length = 0;
    loop {
        let mut line = String::new();
        out.read_line(&mut line).ok().filter(|read| *read > 0)?;
        match line.trim_end().split_once(": ") {
            Some((_, value)) => length = value.parse().unwrap(),
            None => break,
        }
    }
    let mut body = vec![0; length];
    out.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// Answers `agent/list` with an agent that waits in the project `/q`.
fn daemon(data: &Path) {
    let socket = DaemonSocket::bind(data.join(DEFAULT_SOCKET_NAME)).unwrap();
    std::thread::spawn(move || {
        while let Ok(mut stream) = socket.accept() {
            let mut line = String::new();
            let mut input = BufReader::new(stream.try_clone().unwrap());
            let _ = input.read_line(&mut line);
            // A plugin that was killed may leave no request, or half of one.
            let Ok(request) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let agent = json!({ "id": "c-1", "repoRoot": "/q", "worktree": "/wt",
                "state": "waiting", "task": "t", "now": "Bash: ls" });
            let answer = json!({ "id": request["id"], "result": { "agents": [agent], "seen": 1 } });
            let _ = writeln!(stream, "{answer}");
        }
    });
}

#[test]
fn plugins_in_their_own_sandboxes_tell_each_other() {
    if !bwrap_works() {
        assert!(std::env::var_os("CI").is_none(), "bwrap must work in CI");
        println!("skipped other_ruvis_sandbox: bwrap is missing or not permitted");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().canonicalize().unwrap();
    daemon(&data);
    // As one that is killed right after it connects, before it asks.
    drop(UnixStream::connect(data.join(DEFAULT_SOCKET_NAME)).unwrap());
    let mut here = Plugin::start(&data, "/p");
    let there = Plugin::start(&data, "/q");
    assert_eq!(here.pending(), ["q · c-1"]);
    // Killed, not closed: the connection ends with it.
    drop(there);
    assert_eq!(here.pending(), [""; 0]);
    let _there = Plugin::start(&data, "/q");
    assert_eq!(
        here.pending(),
        ["q · c-1"],
        "in the place of the killed one"
    );
}
