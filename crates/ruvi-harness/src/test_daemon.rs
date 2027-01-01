//! Daemons for the tests of the saved chats: a real one, and one whose
//! answers a test gives.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ruvi_harnessd::chats::{Chat, ChatKey, Chats, Talk, WhyUnread, WorksFor, now};
use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use ruvi_harnessd::supervisor::{GlobalQuotas, Supervisor};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::chat::Target;
use ruvi_plugin_sdk::tokio::host::Host;

/// Longest anything here may take on a busy machine.
const LONGEST: Duration = Duration::from_secs(60);

/// What Ruvi was asked: a method and its parameters.
pub type Call = (String, Value);

/// Answers every request to `socket` with `answer`, or with each of an array
/// of them, until the test ends.
pub fn serve(socket: PathBuf, answer: impl Fn(&Value) -> Option<Value> + Send + Sync + 'static) {
    serve_live(socket, move |request, stream, _| {
        if let Some(answer) = answer(request) {
            let one = std::slice::from_ref(&answer);
            for line in answer.as_array().map_or(one, Vec::as_slice) {
                let _ = writeln!(stream, "{line}");
            }
        }
    });
}

/// Gives every request to `socket` to `handle`, with what it writes to and
/// what the client says next.
pub fn serve_live(
    socket: PathBuf,
    handle: impl Fn(&Value, &mut UnixStream, &mut BufReader<UnixStream>) + Send + Sync + 'static,
) {
    let listener = DaemonSocket::bind(socket).unwrap();
    let handle = Arc::new(handle);
    std::thread::spawn(move || {
        while let Ok(mut stream) = listener.accept() {
            let handle = Arc::clone(&handle);
            std::thread::spawn(move || {
                let mut line = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                reader.read_line(&mut line).unwrap();
                if let Ok(request) = serde_json::from_str(&line) {
                    handle(&request, &mut stream, &mut reader);
                }
            });
        }
    });
}

/// The next call to `listener` that a test speaks for, what answers it and
/// what the client says next. The notes that wait are asked for on the side,
/// at any time: that is left unanswered.
pub fn next_call(listener: &DaemonSocket) -> (Value, UnixStream, BufReader<UnixStream>) {
    loop {
        let stream = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        if request["method"] != "memory/waiting" {
            return (request, stream, reader);
        }
    }
}

/// A real daemon that serves one project.
pub struct Daemon {
    dir: tempfile::TempDir,
}

impl Daemon {
    pub fn new() -> Self {
        let daemon = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir(daemon.root()).unwrap();
        let git = crate::git::Git::in_dir(&daemon.root());
        git.run(&["init", "--quiet"]).unwrap();
        let sup = Supervisor::new(daemon.data(), GlobalQuotas::default());
        serve(daemon.socket(), move |request| sup.handle_request(request));
        daemon
    }

    pub fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join("project")
    }

    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    pub fn socket(&self) -> PathBuf {
        self.data().join(DEFAULT_SOCKET_NAME)
    }

    /// The chat of agent `id`, saved as one that did `title` `ago` seconds
    /// ago.
    pub fn chat(&self, id: &str, title: &str, ago: u64) -> Target {
        let chats = Chats::new(&self.data());
        let hold = chats.hold(&ChatKey::new(&self.root(), id).unwrap());
        let chat = Chat {
            id: id.to_owned(),
            backend: "claude".to_owned(),
            session_id: "s-1".to_owned(),
            title: Some(title.to_owned()),
            last_used: now() - ago,
            remade: false,
            reviewed: None,
            reviewed_test: false,
            model: None,
            unread: false,
            why_unread: WhyUnread::default(),
            memory: 0,
            works_for: WorksFor::default(),
            plan_task: None,
            talk: Talk::default(),
            opened: None,
        };
        chats.store(&hold.unwrap(), &chat).unwrap();
        Target {
            id: id.to_owned(),
            project_root: self.root(),
            socket: self.socket().into(),
        }
    }
}

/// A daemon in `dir` that gives each method its answer, and an error to any
/// other. Returns the methods it was asked for.
pub fn fake(dir: &Path, answers: &[(&str, Value)]) -> Arc<Mutex<Vec<String>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    fake_told(dir, answers, move |request| {
        let method = request["method"].as_str().unwrap().to_owned();
        seen.lock().unwrap().push(method);
    });
    asked
}

/// Like [`fake`], but returns the whole requests.
pub fn fake_calls(dir: &Path, answers: &[(&str, Value)]) -> Arc<Mutex<Vec<Value>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    fake_told(dir, answers, move |request| {
        seen.lock().unwrap().push(request.clone());
    });
    asked
}

/// A daemon in `dir` that gives the answers of each method in turn, and the
/// last one from then on. Returns what it was asked.
pub fn fake_calls_in_turn(dir: &Path, answers: &[(&'static str, Value)]) -> Arc<Mutex<Vec<Value>>> {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let (asked, answers) = (Arc::clone(&calls), Mutex::new(answers.to_vec()));
    serve(dir.join(DEFAULT_SOCKET_NAME), move |request| {
        asked.lock().unwrap().push(request.clone());
        let mut answers = answers.lock().unwrap();
        let its = |(method, _): &(&str, Value)| request["method"] == *method;
        let at = answers.iter().position(its).unwrap();
        let more = answers[at + 1..].iter().any(its);
        let answer = answers[at].1.clone();
        if more {
            answers.remove(at);
        }
        Some(json!({ "id": request["id"], "result": answer }))
    });
    calls
}

fn fake_told(dir: &Path, answers: &[(&str, Value)], tell: impl Fn(&Value) + Send + Sync + 'static) {
    let answers: HashMap<String, Value> = answers
        .iter()
        .map(|(method, answer)| ((*method).to_owned(), answer.clone()))
        .collect();
    serve(dir.join(DEFAULT_SOCKET_NAME), move |request| {
        let method = request["method"].as_str().unwrap().to_owned();
        let answer = answers.get(&method).map_or_else(
            || {
                let problem = format!("no {method} here");
                json!({ "id": request["id"], "error": { "code": -1, "message": problem } })
            },
            |answer| json!({ "id": request["id"], "result": answer }),
        );
        tell(request);
        Some(answer)
    });
}

/// Ruvi's end of the plugin.
pub struct Ruvi {
    pub host: Host,
    calls: mpsc::UnboundedReceiver<Value>,
}

impl Ruvi {
    pub fn new() -> Self {
        let (tx, calls) = mpsc::unbounded_channel();
        let host = Host::new(tx);
        Self { host, calls }
    }

    /// The next call, answered with `result`: its method and parameters.
    pub async fn next(&mut self, result: &Value) -> Call {
        let mut call = self.calls.recv().await.unwrap();
        self.host
            .complete(&json!({ "id": call["id"], "result": result }));
        let method = call["method"].as_str().unwrap().to_owned();
        (method, call["params"].take())
    }

    /// `calls` and every one after them, each answered with `result`, until
    /// they are `done` and nothing comes for `quiet`. Quiet alone may be a
    /// machine that is busy.
    pub async fn calls(
        &mut self,
        result: &Value,
        quiet: Duration,
        mut calls: Vec<Call>,
        done: impl Fn(&[Call]) -> bool,
    ) -> Vec<Call> {
        let start = Instant::now();
        loop {
            match tokio::time::timeout(quiet, self.next(result)).await {
                Ok(call) => calls.push(call),
                Err(_) if done(&calls) => return calls,
                Err(_) => assert!(start.elapsed() < LONGEST, "{calls:?}"),
            }
        }
    }

    /// The next call, not answered yet.
    pub async fn call(&mut self) -> Value {
        self.calls.recv().await.unwrap()
    }

    /// Answers `call`.
    pub fn answer(&self, call: &Value, result: &Value) {
        self.host
            .complete(&json!({ "id": call["id"], "result": result }));
    }

    /// Refuses the next call, which must be a `method`.
    pub async fn refuse(&mut self, method: &str) {
        let call = self.call().await;
        assert_eq!(call["method"], method);
        let error = json!({ "code": -32000, "message": "refused" });
        self.host
            .complete(&json!({ "id": call["id"], "error": error }));
    }

    /// Skips an answer to one of Ruvi's own requests.
    pub async fn skip(&mut self) {
        let answer = self.calls.recv().await.unwrap();
        assert!(answer.get("method").is_none(), "{answer}");
    }

    /// The parameters of the next call, which must be a `method`.
    pub async fn take(&mut self, method: &str, result: &Value) -> Value {
        let (called, params) = self.next(result).await;
        assert_eq!(called, method, "{params}");
        params
    }

    /// Whether nothing was called.
    pub fn is_quiet(&self) -> bool {
        self.calls.is_empty()
    }
}
