//! The calls of a team's agent in its chat, against a fake Ruvi and daemon.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ruvi_harnessd::socket::DEFAULT_SOCKET_NAME;
use serde_json::Value;

use super::super::{Start, open, tests::start};
use super::*;
use crate::confirm::{ALLOW, DENY};
use crate::test_daemon::{Ruvi, fake_calls};

const TAB: u64 = 1;

/// A goal whose agent `c-5` waits for a yes to the calls of `hashes`.
fn teams(root: &Path, hashes: &[&str]) -> Teams {
    let ask =
        |hash: &&str| json!({ "tool": "shell", "summary": hash, "input": "{}", "hash": hash });
    let asks: Vec<_> = hashes.iter().map(ask).collect();
    serde_json::from_value(json!({
        "areas": [{ "repoRoot": root, "id": "lsp", "name": "Language server", "place": 1 }],
        "goals": [{
            "id": "goal-1", "name": "More languages", "repoRoot": root, "state": "running",
            "done": 0, "areas": [{ "id": "lsp", "place": 1 }],
            "tasks": [{ "id": "add-go", "goal": "g", "state": "needs_yes", "agent": "c-5",
                "area": "lsp", "asks": asks }],
        }],
    }))
    .unwrap()
}

pub struct Rig {
    pub ruvi: Ruvi,
    pub chats: Chats,
    pub root: PathBuf,
    pub asked: Arc<Mutex<Vec<Value>>>,
    dir: tempfile::TempDir,
}

impl Rig {
    /// An open chat with `c-5`. The daemon takes an answer when it `allows`.
    pub async fn new(allows: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let saved = json!({ "chats": [{ "id": "c-5" }] });
        let checked = json!({ "command": "./gen.sh", "seen": "abc", "differs": [] });
        let answers = [
            ("team/allow", json!({})),
            ("chat/list", saved),
            ("access/check", checked),
            ("access/answer", json!({})),
        ];
        let asked = fake_calls(dir.path(), &answers[usize::from(!allows)..]);
        let mut rig = Self {
            ruvi: Ruvi::new(),
            chats: Chats::default(),
            root: dir.path().canonicalize().unwrap(),
            asked,
            dir,
        };
        let (host, chats, target) = (rig.ruvi.host.clone(), rig.chats.clone(), rig.target());
        let opening = tokio::spawn(async move {
            let start = Start {
                asleep: true,
                ..start()
            };
            open(&host, &chats, target, PathBuf::from("/w"), start).await
        });
        rig.ruvi.take("tab/open", &json!({ "tab": TAB })).await;
        rig.ruvi.take("ui/input/open", &json!({ "input": 3 })).await;
        rig.ruvi.take("chat/pending", &Value::Null).await;
        rig.ruvi.take("ui/input/status", &Value::Null).await;
        opening.await.unwrap().unwrap();
        rig
    }

    pub fn target(&self) -> Target {
        Target {
            id: "c-5".to_owned(),
            project_root: self.root.clone(),
            socket: self.dir.path().join(DEFAULT_SOCKET_NAME).into(),
        }
    }

    fn show(&self, hashes: &[&str]) {
        let teams = teams(&self.root, hashes);
        self.chats.show_team(&self.ruvi.host, &teams);
    }

    /// The next call of `method`. Answers those before it.
    pub async fn until(&mut self, method: &str) -> Value {
        loop {
            let call = self.ruvi.call().await;
            if call["method"] == method {
                return call;
            }
            assert_ne!(call["method"], methods::UI_CONFIRM, "{call}");
            self.ruvi.answer(&call, &Value::Null);
        }
    }

    fn told(&self) -> Vec<Value> {
        let asked = self.asked.lock().unwrap();
        let answers = asked.iter().filter(|call| call["method"] == "team/allow");
        answers.map(|call| call["params"].clone()).collect()
    }
}

#[tokio::test]
async fn a_chat_says_where_its_agent_is_and_asks_each_call_once() {
    let mut rig = Rig::new(true).await;
    rig.show(&["ls", "pwd"]);
    let place = rig.until(methods::CHAT_PLACE).await;
    rig.ruvi.answer(&place, &Value::Null);
    let project = project_name(&rig.root);
    let trail = json!([project, "Language server", "More languages", "add-go"]);
    assert_eq!(place["params"]["trail"], trail);
    assert_eq!(place["params"]["name"], "Language server › c-5");
    let map = &place["params"]["map"];
    assert_eq!(map["title"], project);
    assert_eq!(
        map["active"], "g/goal-1",
        "its one agent is the goal's card"
    );

    let first = rig.until(methods::UI_CONFIRM).await;
    let second = rig.until(methods::UI_CONFIRM).await;
    let (first, second) = if first["params"]["title"] == "Allow shell? ls" {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(second["params"]["title"], "Allow shell? pwd");
    let block = first["params"]["chat"]["block"].as_u64();
    let asking = rig.chats.asking(&rig.target(), "ls").unwrap();
    assert_eq!(asking.1, block);

    rig.ruvi.answer(&first, &json!({ "choice": ALLOW }));
    let update = rig.until(methods::CHAT_UPDATE).await;
    let text = "Allow shell? ls\nInput: {}\nYou allowed it once.";
    assert_eq!(update["params"]["text"], text);
    rig.ruvi.answer(&update, &Value::Null);
    let pending = rig.until(methods::CHAT_PENDING).await;
    assert_eq!(
        pending["params"]["blocks"],
        json!([second["params"]["chat"]["block"]])
    );
    rig.ruvi.answer(&pending, &Value::Null);
    let yes = json!({ "goal": "goal-1", "task": "add-go", "hash": "ls", "allow": true });
    assert_eq!(rig.told(), [yes]);

    // A list from before the answer.
    rig.show(&["ls", "pwd"]);
    rig.ruvi.answer(&second, &json!({ "choice": DENY }));
    let update = rig.until(methods::CHAT_UPDATE).await;
    let text = "Allow shell? pwd\nInput: {}\nYou denied it.";
    assert_eq!(update["params"]["text"], text);
    assert_eq!(rig.told()[1]["allow"], false);
}

#[tokio::test]
async fn a_call_that_is_over_leaves_no_question() {
    let mut rig = Rig::new(true).await;
    rig.show(&["ls"]);
    let question = rig.until(methods::UI_CONFIRM).await;
    rig.show(&[]);
    let cancel = rig
        .until(ruvi_plugin_sdk::tokio::host::CANCEL_REQUEST)
        .await;
    assert_eq!(cancel["params"]["id"], question["id"]);
    let update = rig.until(methods::CHAT_UPDATE).await;
    let text = format!("Allow shell? ls\nInput: {{}}\n{OVER}");
    assert_eq!(update["params"]["text"], text);
    assert_eq!(rig.told(), [] as [Value; 0], "nobody answered");
}

#[tokio::test]
async fn closing_the_chat_is_no_answer() {
    let mut rig = Rig::new(true).await;
    rig.show(&["ls"]);
    let question = rig.until(methods::UI_CONFIRM).await;
    rig.chats.closed(json!({ "input": 3 }));
    // Ruvi ends the questions of a chat that closed with no choice.
    rig.ruvi.answer(&question, &json!({ "choice": null }));
    tokio::task::yield_now().await;
    assert!(rig.chats.asking(&rig.target(), "ls").is_none());
    assert_eq!(rig.told(), [] as [Value; 0]);
}

#[tokio::test]
async fn an_answer_that_did_not_arrive_is_asked_again() {
    let mut rig = Rig::new(false).await;
    rig.show(&["ls"]);
    let question = rig.until(methods::UI_CONFIRM).await;
    rig.ruvi.answer(&question, &json!({ "choice": ALLOW }));
    let update = rig.until(methods::CHAT_UPDATE).await;
    let text = update["params"]["text"].as_str().unwrap();
    assert!(text.contains("did not arrive"), "{text}");
    rig.ruvi.answer(&update, &Value::Null);
    while rig.chats.asking(&rig.target(), "ls").unwrap().1.is_some() {
        tokio::task::yield_now().await;
    }
    rig.show(&["ls"]);
    let again = rig.until(methods::UI_CONFIRM).await;
    assert_ne!(again["params"]["chat"], question["params"]["chat"]);
}

/// Reading a chat costs nothing. Writing in it does.
#[tokio::test]
async fn only_a_message_starts_the_agent_again() {
    let mut rig = Rig::new(true).await;
    rig.show(&["ls"]);
    rig.until(methods::UI_CONFIRM).await;
    let methods = |rig: &Rig| -> Vec<Value> {
        let asked = rig.asked.lock().unwrap();
        asked.iter().map(|call| call["method"].clone()).collect()
    };
    assert!(!methods(&rig).contains(&json!("chat/continue")));
    rig.chats.send(&rig.ruvi.host, 3, "why?", &[]);
    loop {
        let call = rig.until("chat/append").await;
        rig.ruvi.answer(&call, &Value::Null);
        let text = call["params"]["blocks"][0]["text"].as_str().unwrap();
        if text.contains("c-5 did not start") {
            break;
        }
    }
    assert!(methods(&rig).contains(&json!("chat/continue")));
    assert!(!methods(&rig).contains(&json!("agent/prompt")));
}
