//! The home against a fake Ruvi (the host channel) and a fake daemon.

use std::collections::VecDeque;
use std::io::Write;
use std::path::Path;

use ruvi_harnessd::config::HomeConfig;
use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use ruvi_harnessd::supervisor::METHOD_NOT_FOUND as DAEMON_METHOD_NOT_FOUND;
use serde_json::json;

use super::*;
use crate::other_ruvis::OtherRuvis;
use crate::test_daemon::next_call;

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

type Reply = (&'static str, Result<Value, (i64, &'static str)>);

/// Serves one answer per connection, by method, until every one was asked.
fn daemon(dir: &Path, answers: Vec<Reply>) {
    let listener = DaemonSocket::bind(dir.join(DEFAULT_SOCKET_NAME)).unwrap();
    let mut answers = answers;
    std::thread::spawn(move || {
        while !answers.is_empty() {
            let (request, mut stream, _) = next_call(&listener);
            let at = answers.iter().position(|(m, _)| request["method"] == *m);
            let (_, answer) = answers.remove(at.unwrap_or_else(|| {
                panic!("unexpected daemon method: {}", request["method"]);
            }));
            let reply = match answer {
                Ok(result) => json!({ "id": request["id"], "result": result }),
                Err((code, message)) => {
                    json!({ "id": request["id"], "error": { "code": code, "message": message } })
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

/// What all agents spent, of their limit.
fn limits() -> Value {
    let none = json!({ "cap": null, "fromConfig": false });
    json!({
        "all": {
            "cost": { "used": 3_100_000, "cap": 25_000_000 },
            "tokens": { "used": 0, "cap": 2_000_000 },
        },
        "each": { "cost": none, "tokens": none },
        "agent": null,
    })
}

/// The new agent, as `agent/list` has it once its chat opens.
fn listed(root: &Path) -> Value {
    json!({ "agents": [
        { "id": "codex-1", "repoRoot": root, "backend": "codex", "model": "o3" },
    ] })
}

fn sign_ins() -> Value {
    json!({ "signIns": [{
        "agent": "claude", "name": "Claude", "program": "Claude Code",
        "account": { "name": "me", "plan": null, "endsAt": null }, "keptIn": "/kept",
    }] })
}

fn known() -> Vec<Reply> {
    let summary = json!({
        "backends": [
            { "id": "claude", "kind": "driver" },
            { "id": "codex", "kind": "driver" },
            { "id": "old", "kind": "acp" },
        ],
        "last": "codex",
        "agents": [{}, {}, {}],
        "models": {
            "default": { "agent": "claude", "model": "sonnet" },
            "chats": { "agent": "codex", "model": "o3" },
        },
        "limits": {
            "all": { "cost": { "used": 3_100_000, "cap": 25_000_000 } },
        },
        "notices": { "done": false },
        "projectAi": null,
        "worktrees": 2,
        "commands": 1,
        "notes": 2,
        "chats": 4,
    });
    vec![
        ("home/facts", Ok(summary)),
        ("sign_in/list", Ok(sign_ins())),
    ]
}

fn legacy_known() -> Vec<Reply> {
    let backends = json!({ "last": "codex", "backends": [
        { "id": "claude", "kind": "driver" },
        { "id": "codex", "kind": "driver" },
        { "id": "old", "kind": "acp" },
    ] });
    let worktrees = json!({ "worktrees": [{}, {}] });
    vec![
        (
            "home/facts",
            Err((DAEMON_METHOD_NOT_FOUND, "unknown method `home/facts`")),
        ),
        ("backend/list", Ok(backends)),
        ("model/list", Ok(models())),
        ("limit/list", Ok(limits())),
        ("worktree/list", Ok(worktrees)),
        ("chat/list", Ok(json!({ "chats": [{}, {}, {}, {}] }))),
        ("access/list", Ok(json!({ "commands": [{}] }))),
        ("memory/notes", Ok(json!({ "notes": [{}, {}] }))),
        ("agent/list", Ok(json!({ "agents": [{}, {}, {}] }))),
        ("sign_in/list", Ok(sign_ins())),
        ("notice/list", Ok(json!({ "done": false }))),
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
                socket: dir.join(DEFAULT_SOCKET_NAME).into(),
                others: OtherRuvis::default(),
            },
        };
        let (home, host, place) = (rig.home.clone(), rig.host.clone(), rig.place.clone());
        let opening = tokio::spawn(async move {
            home.open(&host, place, &config(), (About::Agent, true))
                .await
        });
        let tab = rig.take(methods::TAB_OPEN, &json!({ "tab": TAB })).await;
        assert_eq!(
            (&tab["home"], &tab["atStart"]),
            (&json!(true), &json!(true))
        );
        let first = rig.take(methods::HOME_UPDATE, &Value::Null).await;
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
            let update = self.take(methods::HOME_UPDATE, &Value::Null).await;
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

fn assert_loaded_menu(update: &Value) {
    let menu = &update["menu"];
    let keys = menu.as_array().unwrap().iter().map(|line| &line["key"]);
    assert_eq!(
        keys.collect::<Vec<_>>(),
        ["n", "m", "p", "w", "c", "r", "t", "a", "l", "o", "s"]
    );
    assert_eq!(
        (&menu[1]["note"], &menu[3]["note"], &menu[4]["note"]),
        (&json!("3 open"), &json!("2"), &json!("4"))
    );
    assert_eq!(menu[7]["note"], "claude · sonnet");
    assert_eq!(menu[8]["note"], "$3.10 of $25.00");
    assert_eq!(
        (&menu[5]["note"], &menu[6]["note"]),
        (&json!("1"), &json!("2"))
    );
    assert_eq!(menu[9]["note"], "3 of 4 on");
    assert_eq!(
        (&menu[10]["key"], &menu[10]["note"]),
        (&json!("s"), &json!("claude · me"))
    );
}

/// The last agent used comes first, an ACP agent never does, and the keys
/// change the mode and the agent. Only `home/facts` and `sign_in/list` are
/// called against a current daemon.
#[tokio::test]
async fn it_offers_the_last_agent_and_real_counts() {
    let dir = tempfile::tempdir().unwrap();
    daemon(dir.path(), known());
    let mut rig = Rig::open(dir.path()).await;
    let update = rig
        .shows(|u| agent(u) == "codex · o3" && !u["menu"][10].is_null())
        .await;
    assert_loaded_menu(&update);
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
            methods::UI_INPUT_STATUS => {
                assert_eq!(call["params"]["status"][0]["text"], "Plan");
                assert_eq!(call["params"]["status"][1]["text"], " · codex · o3");
            }
            methods::HOME_CLOSE => assert_eq!(call["params"]["tab"], TAB),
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
    answers.push(("agent/start", Err((-1, "claude is not installed"))));
    daemon(dir.path(), answers);
    let mut rig = Rig::open(dir.path()).await;
    rig.shows(|u| agent(u) == "codex · o3").await;
    assert!(rig.submit("Count words"));
    let update = rig.shows(|u| u["message"]["style"] == "error").await;
    assert_eq!(
        update["message"]["text"],
        "codex did not start: claude is not installed"
    );
    let back = rig.take(methods::UI_INPUT_RESTORE, &Value::Null).await;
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
    assert!(message.contains("service is not running"), "{message}");
    assert!(rig.submit("Count words"));
    rig.take(methods::UI_INPUT_RESTORE, &Value::Null).await;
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
    let back = rig.take(methods::UI_INPUT_RESTORE, &Value::Null).await;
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

/// Against an older daemon that returns `METHOD_NOT_FOUND` for `home/facts`,
/// the home falls back transparently to the legacy per-method RPC sequence.
#[tokio::test]
async fn method_not_found_falls_back_to_legacy_rpcs() {
    let dir = tempfile::tempdir().unwrap();
    daemon(dir.path(), legacy_known());
    let mut rig = Rig::open(dir.path()).await;
    let update = rig
        .shows(|u| agent(u) == "codex · o3" && !u["menu"][10].is_null())
        .await;
    assert_loaded_menu(&update);
}
