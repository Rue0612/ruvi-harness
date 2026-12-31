//! A chat opened during a turn of its agent, and after one that no Ruvi
//! showed to its end.

use std::io::{BufRead as _, Write as _};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;
use crate::chat::{Start, open};
use crate::models_view::ModelsView;
use crate::sign_in_view::SignInView;
use crate::test_daemon::{Call, Ruvi, serve_live};
use ruvi_plugin_sdk::protocol::methods;

const ID: &str = "claude-1";
const KEY: &str = "00000000000000aa";
/// Long enough to see that nothing comes.
const QUIET: Duration = Duration::from_millis(400);

/// A daemon that a test speaks for in `turn/watch`.
struct Live {
    dir: tempfile::TempDir,
    /// What the daemon says next. Without it the connection breaks.
    says: Option<Sender<Value>>,
    /// The answers to its questions.
    heard: Receiver<Value>,
    calls: Arc<Mutex<Vec<Value>>>,
}

impl Live {
    /// Its saved chat has `blocks`.
    fn new(blocks: &Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (says, script) = channel::<Value>();
        let (answered, heard) = channel();
        let (script, answered) = (Mutex::new(script), Mutex::new(answered));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&calls);
        let read = json!({ "blocks": blocks, "next": null });
        let worktree = dir.path().join("worktree");
        serve_live(dir.path().join("daemon.sock"), move |request, out, back| {
            seen.lock().unwrap().push(request.clone());
            let result = match request["method"].as_str().unwrap() {
                "turn/watch" => {
                    for message in script.lock().unwrap().iter() {
                        writeln!(out, "{message}").unwrap();
                        if message["id"].is_number() {
                            let mut line = String::new();
                            back.read_line(&mut line).unwrap();
                            let answer = serde_json::from_str(&line).unwrap();
                            answered.lock().unwrap().send(answer).unwrap();
                        }
                        if message["id"] == request["id"] && message["method"].is_null() {
                            return;
                        }
                    }
                    return;
                }
                "chat/read" => read.clone(),
                "daemon/status" => json!({ "writePolicy": "review" }),
                "agent/list" => json!({ "agents": [
                    { "id": ID, "worktree": worktree, "state": "idle" }
                ] }),
                "review/prepare" => json!({
                    "base": "b".repeat(40),
                    "head": "c".repeat(40),
                    "plan": {
                        "changes": [
                            { "path": "new.rs", "base": null, "baseSha256": null, "text": "x\n" }
                        ],
                        "leftOut": [],
                        "skipped": { "symlinks": 0, "submodules": 0, "unsafePaths": 0, "other": 0 },
                    },
                    "walkthrough": null,
                }),
                _ => json!({}),
            };
            writeln!(out, "{}", json!({ "id": request["id"], "result": result })).unwrap();
        });
        Self {
            dir,
            says: Some(says),
            heard,
            calls,
        }
    }

    fn say(&self, method: &str, params: &Value) {
        let note = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        self.says.as_ref().unwrap().send(note).unwrap();
    }

    fn kept(&self, ended: bool, lost: u64) {
        self.say(TURNS_KEPT, &json!({ "turns": [KEY] }));
        let turn = json!({ "key": KEY, "mode": "build", "lost": lost, "ended": ended });
        self.say(TURN_STARTED, &turn);
    }

    fn text(&self, text: &str) {
        let output = json!({ "id": ID, "turn": 4, "kind": "text", "text": text });
        self.say("agent/output", &output);
    }

    fn ask(&self, method: &str, params: &Value) {
        let ask = json!({ "jsonrpc": "2.0", "id": 90, "method": method, "params": params });
        self.says.as_ref().unwrap().send(ask).unwrap();
    }

    fn end(&mut self) {
        let result = json!({ "report": { "stop_reason": "end_turn" } });
        self.say(TURN_ENDED, &json!({ "key": KEY, "result": result }));
        self.says = None;
    }

    fn called(&self, method: &str) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        let calls = calls.iter().filter(|call| call["method"] == method);
        calls.map(|call| call["params"].clone()).collect()
    }

    fn open(&self, ruvi: &Ruvi) -> Chats {
        let chats = Chats::new(
            ruvi.host.clone(),
            &SignInView::default(),
            &ModelsView::default(),
            &crate::help::HelpAccess::default(),
        );
        let target = Target {
            id: ID.to_owned(),
            project_root: self.dir.path().join("project"),
            socket: self.dir.path().join("daemon.sock").into(),
        };
        let worktree = self.dir.path().join("worktree");
        let (host, opening) = (ruvi.host.clone(), chats.clone());
        tokio::spawn(
            async move { open(&host, &opening, target, worktree, Start::default()).await },
        );
        chats
    }
}

/// What `ruvi` was asked, after `calls` too, once it is `done` and quiet.
async fn calls(ruvi: &mut Ruvi, calls: Vec<Call>, done: impl Fn(&[Call]) -> bool) -> Vec<Call> {
    let answer = json!({ "tab": 1, "input": 3, "buffers": [], "review": 7, "choice": "allow" });
    ruvi.calls(&answer, QUIET, calls, done).await
}

/// Whether the chat has `count` blocks.
fn blocks(count: usize) -> impl Fn(&[Call]) -> bool {
    move |calls| chat(calls).len() >= count
}

/// The texts of the blocks that `calls` leave in the chat.
fn chat(calls: &[Call]) -> Vec<String> {
    let mut chat: Vec<(Value, String)> = Vec::new();
    for (method, params) in calls {
        let text = params["text"].as_str().unwrap_or_default();
        let its = |(id, _): &&mut (Value, String)| *id == params["block"];
        match method.as_str() {
            methods::CHAT_APPEND => {
                for block in params["blocks"].as_array().unwrap() {
                    let text = block["text"].as_str().unwrap().to_owned();
                    chat.push((block["id"].clone(), text));
                }
            }
            methods::CHAT_WRITE => chat.iter_mut().find(its).unwrap().1.push_str(text),
            methods::CHAT_UPDATE => text.clone_into(&mut chat.iter_mut().find(its).unwrap().1),
            _ => {}
        }
    }
    chat.into_iter().map(|(_, text)| text).collect()
}

fn count(calls: &[Call], method: &str) -> usize {
    calls.iter().filter(|(called, _)| called == method).count()
}

fn before() -> Value {
    json!([
        { "writer": "w", "block": 1, "kind": "user", "text": "Fix it" },
        { "writer": KEY, "block": 1, "kind": "agent", "text": "I lo" },
    ])
}

/// The Ruvi that sent the message was killed. All of the answer is there,
/// once, and the review opens at the end.
#[tokio::test]
async fn a_chat_opened_during_a_turn_goes_on_live() {
    let (mut live, mut ruvi) = (Live::new(&before()), Ruvi::new());
    live.kept(false, 0);
    live.text("I look");
    live.open(&ruvi);
    let look = |calls: &[Call]| chat(calls).last().is_some_and(|last| last == "I look");
    let all = calls(&mut ruvi, Vec::new(), look).await;
    assert_eq!(chat(&all), ["Fix it", "I look"]);
    assert_eq!(count(&all, methods::REVIEW_PROPOSE), 0);
    assert_eq!(live.called("turn/saved").len(), 0);

    live.text(" at it.");
    live.end();
    let saved = |calls: &[Call]| blocks(4)(calls) && !live.called("turn/saved").is_empty();
    let all = calls(&mut ruvi, all, saved).await;
    let shown = chat(&all);
    assert_eq!(shown[..2], ["Fix it", "I look at it."]);
    assert_eq!(shown[2], "claude-1 · turn ended");
    assert!(shown[3].starts_with("Review 7"), "{shown:?}");
    assert_eq!(shown.len(), 4);
    assert_eq!(count(&all, methods::REVIEW_PROPOSE), 1);
    assert_eq!(live.called("turn/saved")[0]["key"], KEY);
}

/// It waits, as in the Ruvi that sent the message, and goes out at the end.
#[tokio::test]
async fn a_message_waits_for_the_turn_that_runs() {
    let (mut live, mut ruvi) = (Live::new(&before()), Ruvi::new());
    live.kept(false, 0);
    let chats = live.open(&ruvi);
    let all = calls(&mut ruvi, Vec::new(), blocks(2)).await;
    chats.submit(&ruvi.host, json!({ "input": 3, "text": "And b.rs" }));
    let all = calls(&mut ruvi, all, blocks(3)).await;
    assert_eq!(live.called("agent/prompt").len(), 0);
    live.end();
    let sent = |_: &[Call]| !live.called("agent/prompt").is_empty();
    calls(&mut ruvi, all, sent).await;
    assert_eq!(live.called("agent/prompt")[0]["prompt"], "And b.rs");
}

/// Only the Ruvi that closed had it, so nothing sends it any more: the chat
/// says so, and its text is back in the box.
#[tokio::test]
async fn a_message_that_waited_in_a_closed_ruvi_goes_back_to_the_box() {
    let blocks = json!([
        { "writer": "w", "block": 1, "kind": "user", "text": "waiting: is my text" },
        { "writer": "w", "block": 2, "kind": "notice", "text": "waiting: Add a test" },
        { "writer": "w", "block": 3, "kind": "notice", "text": "waiting: And b.rs" },
    ]);
    let (mut live, mut ruvi) = (Live::new(&blocks), Ruvi::new());
    live.kept(true, 0);
    live.end();
    live.open(&ruvi);
    let restored = |calls: &[Call]| count(calls, methods::UI_INPUT_RESTORE) > 0;
    let calls = calls(&mut ruvi, Vec::new(), restored).await;
    let shown = chat(&calls);
    let expected = [
        "waiting: is my text",
        "not sent, Ruvi was closed: Add a test",
        "not sent, Ruvi was closed: And b.rs",
    ];
    assert_eq!(shown[..3], expected);
    let restored = calls.iter().find(|(m, _)| m == methods::UI_INPUT_RESTORE);
    assert_eq!(restored.unwrap().1["text"], "Add a test\nAnd b.rs");
    assert_eq!(live.called("agent/prompt").len(), 0);
}

/// What was asked while nobody was there is only told: no dialog opens, and
/// nothing waits for the user.
#[tokio::test]
async fn a_question_of_the_past_is_only_shown() {
    let (mut live, mut ruvi) = (Live::new(&json!([])), Ruvi::new());
    live.kept(true, 0);
    let asked = |ask: u64, tool: &str| {
        let params = json!({ "tool": tool, "summary": "ls\u{1b}[2J" });
        live.say(
            "agent/asked",
            &json!({ "ask": ask, "method": "agent/confirm", "params": params }),
        );
    };
    asked(1, "shell");
    live.say("agent/answered", &json!({ "ask": 1, "answer": null }));
    asked(2, "edit");
    let answer = json!({ "allow": true, "said": "allowed once\u{1b}[2J" });
    live.say("agent/answered", &json!({ "ask": 2, "answer": answer }));
    live.end();
    live.open(&ruvi);
    let calls = calls(&mut ruvi, Vec::new(), blocks(2)).await;
    let shown = chat(&calls);
    assert_eq!(shown[0], format!("Allow shell?\nls[2J\n{NOBODY_THERE}"));
    assert_eq!(shown[1], "Allow edit?\nls[2J\nallowed once[2J");
    assert_eq!(count(&calls, methods::UI_CONFIRM), 0);
}

const NOBODY_THERE: &str = "nobody answered, so nothing was allowed";

/// The Ruvi it was asked in closed, so the user answers here.
#[tokio::test]
async fn a_question_that_still_waits_is_answered_here() {
    let (mut live, mut ruvi) = (Live::new(&json!([])), Ruvi::new());
    live.kept(false, 0);
    let params = json!({ "ask": 1, "id": ID, "tool": "shell", "summary": "ls", "input": "{}" });
    live.ask("agent/confirm", &params);
    live.open(&ruvi);
    let answered = |calls: &[Call]| chat(calls) == ["Allow shell?\nls\nallowed once"];
    let shown = calls(&mut ruvi, Vec::new(), answered).await;
    let answer = live.heard.try_recv().unwrap();
    assert_eq!(
        answer["result"],
        json!({ "allow": true, "said": "allowed once" })
    );
    assert_eq!(count(&shown, methods::UI_CONFIRM), 1);
    assert_eq!(chat(&shown), ["Allow shell?\nls\nallowed once"]);
    live.end();
    calls(&mut ruvi, shown, blocks(2)).await;
}

#[tokio::test]
async fn the_chat_says_that_answers_were_lost() {
    let (mut live, mut ruvi) = (Live::new(&json!([])), Ruvi::new());
    live.kept(true, 2);
    live.end();
    live.open(&ruvi);
    let shown = chat(&calls(&mut ruvi, Vec::new(), blocks(1)).await);
    assert!(
        shown[0].starts_with("lost: 2 earlier answer(s)"),
        "{shown:?}"
    );
}

/// The daemon crashed, or another one took its place: the turn is not
/// confirmed, so if it was kept the next chat that opens shows it.
#[tokio::test]
async fn a_daemon_that_goes_during_the_turn_is_told() {
    let (mut live, mut ruvi) = (Live::new(&json!([])), Ruvi::new());
    live.kept(false, 0);
    live.text("half");
    live.open(&ruvi);
    let all = calls(&mut ruvi, Vec::new(), blocks(1)).await;
    live.says = None;
    let all = calls(&mut ruvi, all, blocks(2)).await;
    let shown = chat(&all);
    assert_eq!(shown[0], "half");
    assert!(shown[1].starts_with("error: "), "{shown:?}");
    assert_eq!(live.called("turn/saved").len(), 0);
}

/// Its tab was closed and opened again while the turn ends: what follows the
/// turn goes on without a tab, so it must not be done twice.
#[tokio::test]
async fn a_turn_this_ruvi_sent_opens_no_second_review() {
    let (mut live, mut ruvi) = (Live::new(&before()), Ruvi::new());
    live.kept(false, 0);
    let chats = live.open(&ruvi);
    chats.saver.as_ref().unwrap().mark_sent(KEY);
    live.end();
    let calls = calls(&mut ruvi, Vec::new(), blocks(3)).await;
    assert_eq!(count(&calls, methods::REVIEW_PROPOSE), 0);
    assert!(chat(&calls)[2].ends_with("turn ended"));
}

/// The Ruvi that sent the message may still ask about the plan, so this one
/// tells the agent nothing by itself.
#[tokio::test]
async fn a_turn_that_the_end_of_the_plan_cut_says_so_and_sends_nothing() {
    let (mut live, mut ruvi) = (Live::new(&json!([])), Ruvi::new());
    live.kept(false, 0);
    live.text("half");
    live.open(&ruvi);
    let all = calls(&mut ruvi, Vec::new(), blocks(1)).await;
    let result = json!({ "planIsOut": true, "report": { "stop_reason": "quota_exhausted" } });
    live.say(TURN_ENDED, &json!({ "key": KEY, "result": result }));
    live.says = None;
    let saved = |calls: &[Call]| blocks(2)(calls) && !live.called("turn/saved").is_empty();
    let all = calls(&mut ruvi, all, saved).await;
    let shown = chat(&all);
    assert_eq!(shown[..2], ["half", PLAN_IS_OUT]);
    assert_eq!(count(&all, methods::UI_CONFIRM), 0);
    assert_eq!(live.called("agent/prompt").len(), 0);
    assert_eq!(live.called("turn/saved")[0]["key"], KEY);
}

/// Without a kept turn the chat opens as ever.
#[tokio::test]
async fn a_chat_that_missed_nothing_opens_its_unfinished_review() {
    let (mut live, mut ruvi) = (Live::new(&before()), Ruvi::new());
    live.say(TURNS_KEPT, &json!({ "turns": [] }));
    live.says = None;
    live.open(&ruvi);
    let proposed = |calls: &[Call]| count(calls, methods::REVIEW_PROPOSE) > 0;
    let calls = calls(&mut ruvi, Vec::new(), proposed).await;
    assert_eq!(count(&calls, methods::REVIEW_PROPOSE), 1);
}
