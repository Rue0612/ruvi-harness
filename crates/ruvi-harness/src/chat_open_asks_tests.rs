//! The calls of an agent that the project's chat opened, in both chats,
//! against a fake Ruvi and daemon.

use std::sync::{Arc, Mutex};

use ruvi_harnessd::socket::DEFAULT_SOCKET_NAME;

use super::*;
use crate::confirm::ALLOW;
use crate::team_asks::OPEN_CHAT;
use crate::test_daemon::{Ruvi, fake_calls};

struct Asking {
    ruvi: Ruvi,
    chats: Chats,
    root: PathBuf,
    asked: Arc<Mutex<Vec<Value>>>,
    dir: tempfile::TempDir,
}

impl Asking {
    /// The project's chat, open.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let rig = Self {
            ruvi: Ruvi::new(),
            chats: Chats::default(),
            root: dir.path().canonicalize().unwrap(),
            asked: fake_calls(dir.path(), &[("agent/allow", json!({}))]),
            dir,
        };
        rig.open(INPUT, TAB, rig.project());
        rig
    }

    fn project(&self) -> Target {
        let socket = self.dir.path().join(DEFAULT_SOCKET_NAME);
        Target::of_project(self.root.clone(), socket.into())
    }

    fn open(&self, input: u64, tab: u64, target: Target) {
        let feed = Feed::new(self.ruvi.host.clone(), tab, News::default());
        self.chats
            .lock()
            .insert(input, super::chat_in(feed, target));
    }

    /// The daemon says that `a-1` waits for a yes to each of `calls`.
    fn waits(&self, calls: &[&str]) {
        let ask =
            |call: &&str| json!({ "tool": "Bash", "summary": call, "input": "{}", "hash": call });
        let asks: Vec<Value> = calls.iter().map(ask).collect();
        let state = if asks.is_empty() { "done" } else { "waiting" };
        let agent = json!([{ "id": "a-1", "repoRoot": self.root, "state": state, "files": 0,
            "asks": asks }]);
        self.chats
            .opened
            .set(serde_json::from_value(agent).unwrap());
        self.chats.show_opened(&self.ruvi.host);
    }

    /// The next question, and what comes before it is answered.
    async fn until(&mut self, method: &str) -> Value {
        loop {
            let call = self.ruvi.call().await;
            if call["method"] == method {
                return call;
            }
            self.ruvi.answer(&call, &Value::Null);
        }
    }
}

#[tokio::test]
async fn the_projects_chat_asks_after_the_answer_that_runs() {
    let mut rig = Asking::new();
    let (feed, outbox) = {
        let chats = rig.chats.lock();
        (chats[&INPUT].feed.clone(), chats[&INPUT].outbox.clone())
    };
    outbox.hold();
    rig.waits(&["ls"]);
    feed.show(note("t", "the answer"));
    let first = rig.until("chat/append").await;
    assert_eq!(first["params"]["blocks"][0]["text"], "t: the answer");
    rig.ruvi.answer(&first, &Value::Null);

    outbox.next(TurnEnd::Finished, &rig.ruvi.host, INPUT, &feed);
    rig.waits(&["ls"]);
    let block = rig.until("chat/append").await;
    let text = &block["params"]["blocks"][0]["text"];
    assert_eq!(text, "a-1: Allow Bash? ls\nInput: {}");
    rig.ruvi.answer(&block, &Value::Null);
    let card = rig.until("ui/confirm").await;
    assert_eq!(card["params"]["title"], "a-1 asks: allow Bash?");
    assert_eq!(card["params"]["chat"]["tab"], TAB);

    // Asked once, however often the daemon says it.
    rig.waits(&["ls"]);
    rig.ruvi.answer(&card, &json!({ "choice": ALLOW }));
    let update = rig.until("chat/update").await;
    let text = update["params"]["text"].as_str().unwrap();
    assert!(text.ends_with("\nYou allowed it once."), "{text}");
    let told = rig.asked.lock().unwrap().clone();
    let params = json!({ "repoPath": rig.root, "id": "a-1", "hash": "ls", "allow": true });
    assert_eq!(told.last().unwrap()["params"], params);
}

#[tokio::test]
async fn both_chats_ask_and_an_answer_ends_the_other_question() {
    let mut rig = Asking::new();
    let its = rig.project().agent("a-1");
    rig.open(INPUT + 1, TAB + 1, its.clone());
    rig.waits(&["ls"]);
    let mut titles = Vec::new();
    for _ in 0..2 {
        let card = rig.until("ui/confirm").await;
        titles.push((
            card["params"]["chat"]["tab"].as_u64().unwrap(),
            card["params"]["title"].as_str().unwrap().to_owned(),
        ));
    }
    titles.sort();
    let expected = [
        (TAB, "a-1 asks: allow Bash?".to_owned()),
        (TAB + 1, "Allow Bash? ls".to_owned()),
    ];
    assert_eq!(titles, expected);
    assert!(rig.chats.asking(&its, "ls").unwrap().1.is_some());

    rig.waits(&[]);
    let mut over = Vec::new();
    while over.len() < 2 {
        let update = rig.until("chat/update").await;
        rig.ruvi.answer(&update, &Value::Null);
        let text = update["params"]["text"].as_str().unwrap().to_owned();
        if text.ends_with("It doesn't wait for you any more.") {
            over.push(update["params"]["tab"].as_u64().unwrap());
        }
    }
    over.sort_unstable();
    assert_eq!(over, [TAB, TAB + 1]);
}

/// A request for a command is asked in the project's chat too, and only of
/// the agents that it opened.
#[tokio::test]
async fn the_projects_chat_asks_for_commands() {
    let mut rig = Asking::new();
    let access =
        |id: &str| json!({ "id": id, "repoRoot": rig.root, "request": "r", "why": "icons" });
    let teams: crate::team_list::Teams =
        serde_json::from_value(json!({ "access": [access("b-2"), access("a-1")] })).unwrap();
    rig.waits(&[]);
    rig.chats.show_access(&rig.ruvi.host, &teams);
    let card = rig.until("ui/confirm").await;
    assert_eq!(card["params"]["title"], "a-1 asks for access");
    let choices = card["params"]["choices"].as_array().unwrap();
    assert_eq!(choices.last().unwrap()["id"], OPEN_CHAT);

    let none = crate::team_list::Teams::default();
    rig.chats.show_access(&rig.ruvi.host, &none);
    let over = rig.until("chat/update").await;
    let text = over["params"]["text"].as_str().unwrap();
    assert_eq!(
        text,
        "a-1 asks for access\n“icons”\nIt doesn't wait for you any more."
    );
}

#[test]
fn a_card_in_the_projects_chat_says_who_asks_and_leads_to_it() {
    let at = || ruvi_plugin_sdk::protocol::ChatBlockRef {
        tab: ruvi_plugin_sdk::protocol::TabRef(TAB),
        block: 1,
    };
    let ask = |tool: &str| Ask {
        tool: tool.to_owned(),
        summary: "ls".to_owned(),
        input: "{}".to_owned(),
        hash: String::new(),
        ..Ask::default()
    };
    let card = crate::team_asks::card_of("a-1", &ask("Bash"), at()).unwrap();
    assert_eq!(card.message, "ls\nInput: {}");
    let ids: Vec<_> = card.choices.iter().map(|choice| &*choice.id).collect();
    assert_eq!(ids, [crate::confirm::DENY, ALLOW, OPEN_CHAT]);
    assert_eq!(card.cancel_id, None, "a chat that closes is no answer");
    let long = "x".repeat(100);
    let card = crate::team_asks::card_of("a-1", &ask(&long), at()).unwrap();
    assert_eq!(card.message, format!("Tool: {long}\nls\nInput: {{}}"));
}
