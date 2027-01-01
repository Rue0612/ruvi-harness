//! The project's chat with the lines of the agents it opened, against a fake
//! Ruvi.

use std::path::PathBuf;

use ruvi_harnessd::chats::messages::Block;
use ruvi_plugin_sdk::protocol::ChatBlockKind;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::*;
use crate::chat::{InTeam, ai_plan};
use crate::chat_feed::{Feed, Opens};
use crate::chat_output::{ChatOut, TurnEnd, note};
use crate::chat_queue::Outbox;
use crate::mode::Mode;
use crate::news::News;
use ruvi_harnessd::config::KeysConfig;

const TAB: u64 = 1;
const INPUT: u64 = 3;
const TASK: &str = "Fix the counter";

struct Rig {
    host: Host,
    rx: mpsc::UnboundedReceiver<Value>,
    chats: Chats,
    news: News,
}

impl Rig {
    fn new() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let (host, chats) = (Host::new(tx), Chats::default());
        let news = News::default();
        let rig = Self {
            host,
            rx,
            chats,
            news,
        };
        let feed = Feed::new(rig.host.clone(), TAB, rig.news.clone())
            .knowing(rig.chats.opened.of("/p".as_ref()));
        rig.add(
            INPUT,
            Target::of_project("/p".into(), PathBuf::from("/s").into()),
            feed,
        );
        rig
    }

    fn add(&self, input: u64, target: Target, feed: Feed) {
        let chat = chat_in(feed, target);
        self.chats.lock().insert(input, chat);
    }

    fn feed(&self) -> Feed {
        self.chats.lock()[&INPUT].feed.clone()
    }

    /// The daemon says how `a-1` is doing.
    fn is(&self, state: &str, files: usize) {
        let one = json!([{ "id": "a-1", "repoRoot": "/p", "state": state, "files": files }]);
        self.chats.opened.set(serde_json::from_value(one).unwrap());
        self.chats.show_opened(&self.host);
    }

    fn opens_one(&self) {
        let (agent, task) = ("a-1".to_owned(), TASK.to_owned());
        self.feed().show(ChatOut::Opened { agent, task });
    }

    /// The next call to Ruvi: its method, and its parameters without the tab.
    async fn next(&mut self) -> (String, Value) {
        let call = self.rx.recv().await.unwrap();
        let answer = json!({ "jsonrpc": "2.0", "id": call["id"], "result": null });
        self.host.complete(&answer);
        let mut params = call["params"].clone();
        params.as_object_mut().unwrap().remove("tab");
        (call["method"].as_str().unwrap().to_owned(), params)
    }

    /// Nothing is on its way to Ruvi.
    async fn is_quiet(&mut self) {
        self.feed().show(note("t", "last"));
        let (_, params) = self.next().await;
        assert_eq!(params["blocks"][0]["text"], "t: last");
    }
}

fn chat_in(feed: Feed, target: Target) -> Chat {
    Chat {
        daemons_gone: 0,
        target,
        worktree: "/w".into(),
        feed,
        outbox: Outbox::default(),
        mode: Mode::Plan,
        ai: None,
        keys: KeysConfig::default(),
        team: InTeam::new(false),
        goals: std::collections::HashMap::new(),
        plan_wait: ai_plan::PlanWait::default(),
    }
}

fn line(state: &str, words: &str, open: &str) -> Value {
    json!({ "state": state, "name": "a-1", "note": words, "open": open })
}

fn appended(id: u64, kind: &str, task: &Value) -> (String, Value) {
    let block = json!({ "id": id, "kind": kind, "text": TASK, "task": task });
    ("chat/append".to_owned(), json!({ "blocks": [block] }))
}

fn updated(id: u64, task: &Value) -> (String, Value) {
    let params = json!({ "block": id, "text": TASK, "task": task });
    ("chat/update".to_owned(), params)
}

fn pending(blocks: &[u64]) -> (String, Value) {
    ("chat/pending".to_owned(), json!({ "blocks": blocks }))
}

#[tokio::test]
async fn a_line_follows_its_agent_and_its_end_comes_after_the_answer() {
    let mut rig = Rig::new();
    let outbox = rig.chats.lock()[&INPUT].outbox.clone();
    outbox.hold();
    rig.is("working", 0);
    rig.opens_one();
    let working = line("working", "working", "open its chat");
    assert_eq!(rig.next().await, appended(1, "subtask", &working));
    rig.is("waiting", 0);
    let asks = line("waiting", "needs you", "open its chat");
    assert_eq!(rig.next().await, updated(1, &asks));

    // The answer still runs.
    rig.is("done", 2);
    let done = line("done", "review ready", "open the review");
    assert_eq!(rig.next().await, updated(1, &done));
    rig.is_quiet().await;
    let mut heard = rig.news.listen();
    heard.mark_unchanged();
    assert!(
        outbox
            .next(TurnEnd::Finished, &rig.host, INPUT, &rig.feed())
            .is_none()
    );
    assert!(heard.has_changed().unwrap(), "the chat is looked at again");
    rig.chats.show_opened(&rig.host);
    let ended = line("done", "finished · 2 files", "open the review");
    assert_eq!(rig.next().await, appended(3, "task", &ended));
    assert_eq!(rig.next().await, pending(&[3]));
    // So the pending list must not have it a second time.
    let has_line = |chats: &Chats, root: &str, id| chats.has_line_of(root.as_ref(), id);
    assert!(has_line(&rig.chats, "/p", "a-1"));
    assert!(!has_line(&rig.chats, "/p", "a-2") && !has_line(&rig.chats, "/q", "a-1"));

    // Once only, until the user is done with the review.
    rig.chats.show_opened(&rig.host);
    rig.is_quiet().await;
    rig.is("done", 0);
    let over = line("done", "finished", "open its chat");
    assert_eq!(rig.next().await, updated(1, &over));
    assert_eq!(rig.next().await, updated(3, &over));
    assert_eq!(rig.next().await, pending(&[]));
    assert!(!has_line(&rig.chats, "/p", "a-1"));
}

#[tokio::test]
async fn an_open_chat_has_the_review_itself() {
    let mut rig = Rig::new();
    let target = Target {
        id: "a-1".to_owned(),
        ..rig.chats.lock()[&INPUT].target.clone()
    };
    let feed = Feed::new(rig.host.clone(), TAB + 1, News::default());
    rig.add(INPUT + 1, target, feed);
    rig.is("done", 1);
    rig.opens_one();
    rig.chats.show_opened(&rig.host);
    let done = line("done", "review ready", "open the review");
    assert_eq!(rig.next().await, appended(1, "subtask", &done));
    let ended = line("done", "finished · 1 file", "open the review");
    assert_eq!(rig.next().await, appended(2, "task", &ended));
    rig.is_quiet().await;
}

#[tokio::test]
async fn a_saved_line_knows_its_agent() {
    let mut rig = Rig::new();
    rig.is("failed", 0);
    let block = |number, writer: &str, kind: &str| Block {
        writer: writer.to_owned(),
        block: number,
        kind: kind.to_owned(),
        text: TASK.to_owned(),
        names: Some("a-1".to_owned()),
        at: None,
    };
    let saver = crate::chat_history::Saver::new(rig.host.clone());
    let target = rig.chats.lock()[&INPUT].target.clone();
    let history = vec![block(1, "turn", "subtask"), block(1, "ended-a-1", "task")];
    let feed = rig.feed().saved(saver, target, history);
    let failed = line("failed", "failed", "open its chat");
    let (_, shown) = rig.next().await;
    assert_eq!(shown["blocks"][0]["task"], failed);
    assert_eq!(shown["blocks"][1]["task"], failed);
    assert_eq!(feed.opens(2), Some(Opens::Agent("a-1".to_owned())));
    assert_eq!(
        rig.chats.agent_at(TAB, 1),
        Some(("/p".into(), "a-1".to_owned()))
    );
    // The line about its end is there.
    rig.chats.show_opened(&rig.host);
    rig.is_quiet().await;
}

#[tokio::test]
async fn the_review_is_found_once_the_chat_opened_it() {
    let rig = Rig::new();
    let target = rig.chats.lock()[&INPUT].target.clone();
    let feed = Feed::new(rig.host.clone(), TAB, rig.chats.news.clone());
    let outbox = {
        let mut chats = rig.chats.lock();
        let chat = chats.get_mut(&INPUT).unwrap();
        chat.feed = feed.clone();
        chat.outbox.clone()
    };
    outbox.hold();
    let find = tokio::spawn({
        let (chats, target) = (rig.chats.clone(), target.clone());
        async move { chats.review_of(&target).await }
    });
    tokio::task::yield_now().await;
    feed.wait(ChatBlockKind::Review, "r", Some(Opens::Review(7)));
    assert_eq!(find.await.unwrap(), Some(7));

    // A chat that opens none is not waited for.
    feed.settle(1);
    outbox.next(TurnEnd::Finished, &rig.host, INPUT, &feed);
    assert_eq!(rig.chats.review_of(&target).await, None);
}

/// The daemon says that a goal planned here is in `state`.
fn planned(rig: &Rig, state: &str) {
    let goal = json!([{ "id": "goal-1", "name": "n", "repoRoot": "/p", "state": state,
        "done": 0, "tasks": [] }]);
    let goals = serde_json::from_value(goal).unwrap();
    rig.chats.opened.set(Vec::new());
    rig.chats.opened.set_plans(goals, Vec::new());
    rig.chats.show_opened(&rig.host);
}

#[tokio::test]
async fn a_plan_has_a_line_until_its_work_ended() {
    let mut rig = Rig::new();
    let line = |state: &str, note: &str, open: &str| json!({ "state": state, "name": "plan", "note": note, "open": open });
    planned(&rig, "draft");
    let (agent, task) = ("plan:goal-1".to_owned(), TASK.to_owned());
    rig.feed().show(ChatOut::Opened { agent, task });
    let waits = line("waiting", "needs you", "read the plan");
    assert_eq!(rig.next().await, appended(1, "subtask", &waits));
    assert!(matches!(rig.chats.plan_at(TAB, 1), Some(PlanLine::Of(_))));
    planned(&rig, "done");
    let done = line("done", "finished", "show it on the map");
    assert_eq!(rig.next().await, updated(1, &done));
    assert_eq!(rig.next().await, appended(2, "task", &done));
    rig.is_quiet().await;
    rig.chats.opened.set_plans(Vec::new(), Vec::new());
    assert!(matches!(rig.chats.plan_at(TAB, 1), Some(PlanLine::Gone)));
    assert!(rig.chats.plan_at(TAB, 3).is_none(), "no line of a plan");
}

/// The user wrote nothing, so no turn of this Ruvi shows that answer.
#[tokio::test]
async fn an_answer_to_no_message_is_looked_for_in_the_open_chat() {
    let rig = Rig::new();
    let looks = |rig: &Rig| rig.chats.lock()[&INPUT].team.looks;
    rig.chats.show_opened(&rig.host);
    assert!(!looks(&rig));
    rig.chats
        .opened
        .set_plans(Vec::new(), vec!["/other".into()]);
    rig.chats.show_opened(&rig.host);
    assert!(!looks(&rig), "it is of another project");
    rig.chats.opened.set_plans(Vec::new(), vec!["/p".into()]);
    let outbox = rig.chats.lock()[&INPUT].outbox.clone();
    outbox.hold();
    rig.chats.show_opened(&rig.host);
    assert!(!looks(&rig), "a turn has the end of the chat");
    outbox.next(TurnEnd::Finished, &rig.host, INPUT, &rig.feed());
    rig.chats.show_opened(&rig.host);
    assert!(looks(&rig));
}

/// The AI of this chat only reads. It hears the choice in its turn, and opens
/// that agent itself.
#[tokio::test]
async fn one_agent_for_the_plan_is_not_this_one() {
    let rig = Rig::new();
    assert!(rig.chats.work_alone(&rig.host, INPUT).is_none());
    assert_eq!(rig.chats.lock()[&INPUT].mode, Mode::Plan);
}

#[path = "chat_open_asks_tests.rs"]
mod asks;
