//! The home against a fake Ruvi (the host channel) and a fake daemon.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

use ruvi_harnessd::config::HomeConfig;
use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use serde_json::json;

use super::*;

const TAB: u64 = 7;
const BOX: u64 = 8;
const CHAT_TAB: u64 = 9;
const CHAT_BOX: u64 = 10;

type Calls = mpsc::UnboundedReceiver<Value>;

struct Rig {
    home: Home,
    host: Host,
    chats: Chats,
    calls: Calls,
    /// Calls that came before the one a test waited for.
    early: VecDeque<Value>,
    place: Place,
}

fn config() -> HarnessConfig {
    HarnessConfig {
        home: HomeConfig {
            animation: false,
            ..HomeConfig::default()
        },
        ..HarnessConfig::default()
    }
}

/// Serves one answer per connection, by method, until every one was asked.
fn daemon(dir: &Path, answers: Vec<(&'static str, Result<Value, &'static str>)>) {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    let mut answers = answers;
    std::thread::spawn(move || {
        while !answers.is_empty() {
            let (stream, _) = listener.accept_verified().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let at = answers.iter().position(|(m, _)| request["method"] == *m);
            let (_, answer) = answers.remove(at.unwrap());
            let mut stream = stream;
            let reply = match answer {
                Ok(result) => json!({ "id": request["id"], "result": result }),
                Err(message) => {
                    json!({ "id": request["id"], "error": { "code": -1, "message": message } })
                }
            };
            writeln!(stream, "{reply}").unwrap();
        }
    });
}

/// Sonnet for all, and Opus for the chats.
fn models() -> Value {
    json!({
        "default": { "agent": "claude", "model": "sonnet" },
        "chats": { "agent": "codex", "model": "o3" },
        "agents": [],
    })
}

/// The new agent, as `agent/list` has it once its chat opens.
fn listed(root: &Path) -> Value {
    json!({ "agents": [
        { "id": "codex-1", "repoRoot": root, "backend": "codex", "model": "o3" },
    ] })
}

fn known() -> Vec<(&'static str, Result<Value, &'static str>)> {
    let backends = json!({ "last": "codex", "backends": [
        { "id": "claude", "kind": "driver" },
        { "id": "codex", "kind": "driver" },
        { "id": "old", "kind": "acp" },
    ] });
    let worktrees = json!({ "worktrees": [{}, {}] });
    vec![
        ("backend/list", Ok(backends)),
        ("model/list", Ok(models())),
        ("worktree/list", Ok(worktrees)),
        ("chat/list", Ok(json!({ "chats": [{}, {}, {}, {}] }))),
        ("agent/list", Ok(json!({ "agents": [{}, {}, {}] }))),
    ]
}

impl Rig {
    async fn open(dir: &Path) -> Self {
        let (tx, calls) = mpsc::unbounded_channel();
        let mut rig = Self {
            home: Home::default(),
            host: Host::new(tx),
            chats: Chats::default(),
            calls,
            early: VecDeque::new(),
            place: Place {
                root: Some(dir.to_owned()),
                data_dir: dir.to_owned(),
                socket: dir.join(DEFAULT_SOCKET_NAME),
            },
        };
        let (home, host, place) = (rig.home.clone(), rig.host.clone(), rig.place.clone());
        let opening =
            tokio::spawn(async move { home.open(&host, place, None, &config(), true).await });
        let tab = rig.take(methods::TAB_OPEN, &json!({ "tab": TAB })).await;
        assert_eq!(
            (&tab["home"], &tab["atStart"]),
            (&json!(true), &json!(true))
        );
        let first = rig.take(home_methods::HOME_UPDATE, &Value::Null).await;
        assert_eq!(first["status"][0]["text"], "Build");
        let input = rig
            .take(methods::UI_INPUT_OPEN, &json!({ "input": BOX }))
            .await;
        let keys: Vec<&Value> = input["keys"].as_array().unwrap().iter().collect();
        assert_eq!(
            (&keys[0]["key"], &keys[1]["key"], &keys[2]["key"]),
            (&json!("<Tab>"), &json!("<C-a>"), &json!("<C-o>"))
        );
        opening.await.unwrap().unwrap();
        rig
    }

    /// The parameters of the next `method` call, answered with `result`.
    /// Other calls wait for their turn: Ruvi gets them from separate tasks.
    async fn take(&mut self, method: &str, result: &Value) -> Value {
        let early = self.early.iter().position(|c| c["method"] == method);
        let call = match early.and_then(|at| self.early.remove(at)) {
            Some(call) => call,
            None => loop {
                let call = self.calls.recv().await.unwrap();
                if call["method"] == method {
                    break call;
                }
                self.early.push_back(call);
            },
        };
        self.host
            .complete(&json!({ "id": call["id"], "result": result }));
        call["params"].clone()
    }

    /// The first update that `matches`.
    async fn shows(&mut self, matches: impl Fn(&Value) -> bool) -> Value {
        loop {
            let update = self.take(home_methods::HOME_UPDATE, &Value::Null).await;
            if matches(&update) {
                return update;
            }
        }
    }

    fn submit(&self, text: &str) -> bool {
        let params = json!({ "input": BOX, "text": text });
        self.home
            .submit(&self.host, &self.chats, &self.place, &params)
    }
}

fn agent(update: &Value) -> &Value {
    &update["status"][2]["text"]
}

/// The last agent used comes first, an ACP agent never does, and the keys
/// change the mode and the agent.
#[tokio::test]
async fn it_offers_the_last_agent_and_real_counts() {
    let dir = tempfile::tempdir().unwrap();
    daemon(dir.path(), known());
    let mut rig = Rig::open(dir.path()).await;
    let update = rig.shows(|u| agent(u) == "codex · o3").await;
    let menu = &update["menu"];
    let keys = menu.as_array().unwrap().iter().map(|line| &line["key"]);
    assert_eq!(keys.collect::<Vec<_>>(), ["n", "m", "p", "w", "c", "a"]);
    assert_eq!(
        (&menu[1]["note"], &menu[3]["note"], &menu[4]["note"]),
        (&json!("3 open"), &json!("2"), &json!("4"))
    );
    assert_eq!(menu[5]["note"], "claude · sonnet");
    let chosen = |tab: u64| rig.home.action(json!({ "tab": tab, "action": MAP }));
    assert_eq!(
        (chosen(TAB).as_deref(), chosen(CHAT_TAB)),
        (Some(MAP), None)
    );

    let press = |action: &str| json!({ "input": BOX, "action": action });
    assert!(rig.home.asks_chats(&press(CHATS)));
    assert!(!rig.home.asks_chats(&press(SWITCH_AGENT)));
    assert!(rig.home.key(&press(SWITCH_AGENT)));
    rig.shows(|u| agent(u) == "claude").await;
    assert!(rig.home.key(&press(SWITCH_MODE)));
    let update = rig.shows(|u| u["status"][0]["text"] == "Plan").await;
    assert_eq!(update["accent"], "warn");
    assert!(
        !rig.home
            .key(&json!({ "input": CHAT_BOX, "action": SWITCH_MODE }))
    );
}

/// The text opens a chat in the home's mode, and the home goes away.
#[tokio::test]
async fn a_text_becomes_the_first_message_of_a_new_chat() {
    let dir = tempfile::tempdir().unwrap();
    let mut answers = known();
    let started = json!({ "agent": { "id": "codex-1", "worktree": dir.path() } });
    answers.push(("agent/start", Ok(started)));
    answers.push(("agent/list", Ok(listed(dir.path()))));
    daemon(dir.path(), answers);
    let mut rig = Rig::open(dir.path()).await;
    rig.shows(|u| agent(u) == "codex · o3").await;
    rig.home
        .key(&json!({ "input": BOX, "action": SWITCH_MODE }));
    assert!(rig.submit("Count words"));

    let tab = json!({ "tab": CHAT_TAB });
    let opened = rig.take(methods::TAB_OPEN, &tab).await;
    assert_eq!(opened["title"], "Chat codex-1");
    let input = json!({ "input": CHAT_BOX });
    rig.take(methods::UI_INPUT_OPEN, &input).await;
    rig.take(methods::CHAT_PENDING, &Value::Null).await;
    let mut seen = Vec::new();
    while seen.len() < 4 {
        let call = rig.calls.recv().await.unwrap();
        rig.host
            .complete(&json!({ "id": call["id"], "result": null }));
        let method = call["method"].as_str().unwrap().to_owned();
        match method.as_str() {
            home_methods::UI_INPUT_STATUS => {
                assert_eq!(call["params"]["status"][0]["text"], "Plan");
                assert_eq!(call["params"]["status"][1]["text"], " · codex · o3");
            }
            home_methods::HOME_CLOSE => assert_eq!(call["params"]["tab"], TAB),
            methods::CHAT_APPEND => {
                assert_eq!(call["params"]["blocks"][0]["text"], "Count words");
            }
            methods::EDITOR_DIAGNOSTICS => {}
            _ => continue,
        }
        seen.push(method);
    }
}

/// An agent that doesn't start leaves the text in the box and says why.
#[tokio::test]
async fn a_failed_start_gives_the_text_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut answers = known();
    answers.push(("agent/start", Err("claude is not installed")));
    daemon(dir.path(), answers);
    let mut rig = Rig::open(dir.path()).await;
    rig.shows(|u| agent(u) == "codex · o3").await;
    assert!(rig.submit("Count words"));
    let update = rig.shows(|u| u["message"]["style"] == "error").await;
    assert_eq!(
        update["message"]["text"],
        "codex did not start: claude is not installed"
    );
    let back = rig.take(home_methods::UI_INPUT_RESTORE, &Value::Null).await;
    assert_eq!(back, json!({ "input": BOX, "text": "Count words" }));
}

/// Without the daemon the home still opens, says what is wrong, and keeps
/// the text.
#[tokio::test]
async fn without_the_daemon_it_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::open(dir.path()).await;
    let update = rig.shows(|u| u["message"]["style"] == "warn").await;
    let message = update["message"]["text"].as_str().unwrap();
    assert!(
        message.contains("ruvi-harnessd is not running"),
        "{message}"
    );
    assert!(rig.submit("Count words"));
    rig.take(home_methods::UI_INPUT_RESTORE, &Value::Null).await;
}

#[tokio::test]
async fn a_closed_home_takes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::open(dir.path()).await;
    rig.home.closed(&json!({ "input": BOX }));
    assert!(!rig.submit("Count words"));
    assert!(
        !rig.home
            .key(&json!({ "input": BOX, "action": SWITCH_MODE }))
    );
}

/// With the daemon off the text comes back with the reason, and once it runs
/// the same text starts the last agent, with no need to reopen the home.
#[tokio::test]
async fn a_daemon_started_later_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::open(dir.path()).await;
    let off = |u: &Value| {
        u["message"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("not running"))
    };
    rig.shows(off).await;
    assert!(rig.submit("Count words"));
    let back = rig.take(home_methods::UI_INPUT_RESTORE, &Value::Null).await;
    assert_eq!(back["text"], "Count words");
    rig.shows(|u| off(u) && u["message"]["style"] == "error")
        .await;

    let mut answers = known();
    let started = json!({ "agent": { "id": "codex-1", "worktree": dir.path() } });
    answers.push(("agent/start", Ok(started)));
    answers.push(("agent/list", Ok(listed(dir.path()))));
    daemon(dir.path(), answers);
    assert!(rig.submit("Count words"));
    let chat = rig
        .take(methods::TAB_OPEN, &json!({ "tab": CHAT_TAB }))
        .await;
    assert_eq!(chat["title"], "Chat codex-1");
}

#[tokio::test]
async fn home_targeted_at_another_project_shows_its_name_and_launches_there() {
    assert!(!OLD_RUVI.contains("decision"));
    let dir = tempfile::tempdir().unwrap();
    let other = dir.path().join("other-repo");
    std::fs::create_dir(&other).unwrap();
    let listener = DaemonSocket::bind(dir.path().join(DEFAULT_SOCKET_NAME)).unwrap();
    let expected_repo = other.clone();
    let worktree = dir.path().to_owned();
    let saw_start = Arc::new(Mutex::new(None::<String>));
    let seen_start = Arc::clone(&saw_start);
    let listed_repo = other.clone();
    std::thread::spawn(move || {
        let mut answers = known();
        let started = json!({ "agent": { "id": "codex-2", "worktree": worktree } });
        answers.push(("agent/start", Ok(started)));
        answers.push(("agent/list", Ok(listed(&listed_repo))));
        while !answers.is_empty() {
            let (mut stream, _) = listener.accept_verified().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            if request["method"] == "agent/start" {
                *seen_start.lock().unwrap() =
                    request["params"]["repoPath"].as_str().map(str::to_owned);
            }
            let at = answers.iter().position(|(m, _)| request["method"] == *m);
            let (_, answer) = answers.remove(at.unwrap());
            let reply = json!({ "id": request["id"], "result": answer.unwrap() });
            writeln!(stream, "{reply}").unwrap();
        }
    });

    let (tx, calls) = mpsc::unbounded_channel();
    let mut rig = Rig {
        home: Home::default(),
        host: Host::new(tx),
        chats: Chats::default(),
        calls,
        early: VecDeque::new(),
        place: Place {
            root: Some(dir.path().to_owned()),
            data_dir: dir.path().to_owned(),
            socket: dir.path().join(DEFAULT_SOCKET_NAME),
        },
    };
    let (home, host, place) = (rig.home.clone(), rig.host.clone(), rig.place.clone());
    let target = other.clone();
    let opening = tokio::spawn(async move {
        home.open(&host, place, Some(target), &config(), false)
            .await
    });
    let tab = rig.take(methods::TAB_OPEN, &json!({ "tab": TAB })).await;
    assert_eq!(tab["root"], json!(other));
    let first = rig.take(home_methods::HOME_UPDATE, &Value::Null).await;
    assert_eq!(first["status"][2]["text"], "other-repo");
    rig.take(methods::UI_INPUT_OPEN, &json!({ "input": BOX }))
        .await;
    opening.await.unwrap().unwrap();

    let update = rig.shows(|u| agent(u) == "codex · o3").await;
    assert_eq!(update["status"][4]["text"], "other-repo");
    assert_eq!(update["status"][4]["style"], "info");

    assert!(rig.submit("Check tests"));
    let chat = rig
        .take(methods::TAB_OPEN, &json!({ "tab": CHAT_TAB }))
        .await;
    assert_eq!(chat["title"], "Chat codex-2");
    assert_eq!(
        saw_start.lock().unwrap().as_deref(),
        Some(expected_repo.to_string_lossy().as_ref())
    );
}
