//! The card of a chat whose AI's plan ran out.

use std::sync::Condvar;

use super::signing_in::{asked, until, until_turn_ends};
use super::*;

/// Most calls of `agent/list` in one test.
const LISTS: usize = 12;

/// The plan that a fake daemon tells, with the number of its last change.
#[derive(Clone)]
struct Told(Arc<(Mutex<(u64, Value)>, Condvar)>);

impl Told {
    fn new(extra_usage: bool) -> Self {
        let plan = json!({ "agent": "claude", "name": "Claude", "renews": "at 15:24",
            "renewed": false, "reason": "r", "extraUsage": extra_usage, "answer": null,
            "goals": [] });
        Self(Arc::new((Mutex::new((1, plan)), Condvar::new())))
    }

    fn change(&self, change: impl FnOnce(&mut Value)) {
        let mut now = self.0.0.lock().unwrap();
        now.0 += 1;
        change(&mut now.1);
        self.0.1.notify_all();
    }

    fn answered(&self) -> Value {
        self.0.0.lock().unwrap().1["answer"].clone()
    }

    /// `agent/list`, which waits for a change after `seen`.
    fn list(&self) -> Handler {
        let told = self.clone();
        Box::new(move |request, writer| {
            let seen = request["params"]["seen"].as_u64();
            let now = told.0.0.lock().unwrap();
            let now = told.0.1.wait_while(now, |now| Some(now.0) == seen).unwrap();
            let agent = json!({ "id": ID, "repoRoot": "/p", "backend": "claude",
                "worktree": "/w", "branch": "b", "state": "idle" });
            let plans = match &now.1 {
                Value::Null => json!([]),
                plan => json!([plan]),
            };
            let list = json!({ "agents": [agent], "goals": [], "areas": [],
                "plans": plans, "seen": now.0 });
            reply(writer, request, &list);
        })
    }

    /// `plan/answer`.
    fn answer(&self) -> Handler {
        let told = self.clone();
        Box::new(move |request, writer| {
            assert_eq!(request["params"]["agent"], "claude");
            let answer = request["params"]["answer"].clone();
            told.change(|plan| plan["answer"] = answer);
            reply(writer, request, &json!({}));
        })
    }

    /// A daemon that tells this plan, with `more`.
    fn daemon(&self, dir: &Path, more: Vec<(&'static str, Handler)>) {
        let lists = (0..LISTS).map(|_| ("agent/list", self.list()));
        let mut handlers: Vec<_> = lists.collect();
        handlers.extend(more);
        drop(daemon(dir, handlers));
    }
}

/// A turn that wrote `said` before the plan ran out.
fn cut(said: &'static str) -> Handler {
    Box::new(move |request, writer| {
        if !said.is_empty() {
            let params = json!({ "id": ID, "turn": 1, "kind": "text", "text": said });
            let note = json!({ "jsonrpc": "2.0", "method": "agent/output", "params": params });
            writeln!(writer, "{note}").unwrap();
        }
        let result = json!({ "planIsOut": true, "report": { "stop_reason": "quota_exhausted" } });
        reply(writer, request, &result);
    })
}

fn choices(card: &Value) -> Vec<&str> {
    let choices = card["params"]["choices"].as_array().unwrap().iter();
    choices.map(|c| c["id"].as_str().unwrap()).collect()
}

/// The user waits, and the message goes out by itself once the plan renewed.
#[tokio::test]
async fn a_chat_that_waits_goes_on_when_the_plan_renews() {
    let (dir, told) = (tempfile::tempdir().unwrap(), Told::new(false));
    let calls = vec![
        ("agent/prompt", cut("")),
        ("plan/answer", told.answer()),
        ("agent/prompt", asked("go")),
    ];
    told.daemon(dir.path(), calls);
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    assert_eq!(card["params"]["title"], "Your Claude plan ran out");
    assert_eq!(card["params"]["defaultId"], "wait");
    assert_eq!(card["params"]["approveId"], Value::Null, "no approve key");
    assert_eq!(choices(&card), ["wait", "another", "stop"]);
    answer(&host, &card, &json!({ "choice": "wait" }));

    let (card, texts) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    assert!(texts.contains("goes on by itself"), "{texts}");
    assert_eq!(choices(&card), ["now", "another", "stop"]);
    told.change(|plan| plan["answer"] = json!("now"));
    let texts = until_turn_ends(&host, &mut rx).await;
    assert!(texts.contains("The agent goes on."), "{texts}");
}

/// Paying is never the answer under the cursor, and one yes is enough for
/// an agent that had started to work.
#[tokio::test]
async fn paying_takes_a_choice_of_its_own() {
    let (dir, told) = (tempfile::tempdir().unwrap(), Told::new(true));
    let calls = vec![
        ("agent/prompt", cut("Looking.")),
        ("plan/answer", told.answer()),
        ("plan/answer", told.answer()),
        ("agent/prompt", asked("Go on where you stopped.")),
    ];
    told.daemon(dir.path(), calls);
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    assert_eq!(choices(&card), ["wait", "extra", "another", "stop"]);
    assert_eq!(card["params"]["defaultId"], "wait");
    answer(&host, &card, &json!({ "choice": "wait" }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    assert_eq!(choices(&card), ["extra", "another", "stop"]);
    assert_eq!(card["params"]["defaultId"], "another");
    answer(&host, &card, &json!({ "choice": "extra" }));
    let texts = until_turn_ends(&host, &mut rx).await;
    assert!(texts.contains("paid extra usage until"), "{texts}");
    assert_eq!(told.answered(), "extra");
}

/// "Stop here" gives the message back, and nothing more is sent.
#[tokio::test]
async fn stopping_gives_the_message_back() {
    let (dir, told) = (tempfile::tempdir().unwrap(), Told::new(false));
    let calls = vec![("agent/prompt", cut("")), ("plan/answer", told.answer())];
    told.daemon(dir.path(), calls);
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    answer(&host, &card, &json!({ "choice": "stop" }));
    let (back, _) = until(&host, &mut rx, methods::UI_INPUT_RESTORE).await;
    assert_eq!(back["params"]["text"], "go");
    assert!(!chats.lock()[&INPUT].outbox.is_running());
}

/// A question that left with its tab answers for no other agent.
#[tokio::test]
async fn a_closed_chat_answers_for_nobody() {
    let (dir, told) = (tempfile::tempdir().unwrap(), Told::new(false));
    told.daemon(dir.path(), vec![("agent/prompt", cut(""))]);
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    answer(&host, &card, &json!({ "choice": null }));
    until(&host, &mut rx, methods::UI_INPUT_RESTORE).await;
    assert_eq!(told.answered(), Value::Null);
}

/// Another AI takes the message, once the user chose one in the window.
#[tokio::test]
async fn another_ai_is_chosen_in_the_window_of_models() {
    let (dir, told) = (tempfile::tempdir().unwrap(), Told::new(false));
    let list = |request: &Value, writer: &mut UnixStream| {
        reply(writer, request, &json!({ "agents": [], "roles": {} }));
    };
    let calls: Vec<(_, Handler)> = vec![
        ("agent/prompt", cut("Half.")),
        ("model/list", Box::new(list)),
    ];
    told.daemon(dir.path(), calls);
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    answer(&host, &card, &json!({ "choice": "another" }));
    let (back, _) = until(&host, &mut rx, methods::UI_INPUT_RESTORE).await;
    assert_eq!(back["params"]["text"], "Go on where you stopped.");
    assert_eq!(told.answered(), Value::Null, "the others still wait");
}
