//! The card of a chat whose AI's plan ran out.

use std::path::Path;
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

/// Answers calls until `chat/pending` clears, asserting no `ui/confirm` arrives.
async fn until_settled(host: &Host, rx: &mut mpsc::UnboundedReceiver<Value>) -> String {
    let mut texts = String::new();
    loop {
        let call = rx.recv().await.unwrap();
        assert_ne!(
            call["method"],
            methods::UI_CONFIRM,
            "unexpected confirm while waiting: {call}"
        );
        let params = &call["params"];
        for text in [&params["text"], &params["blocks"][0]["text"]] {
            texts.push_str(text.as_str().unwrap_or_default());
            texts.push('\n');
        }
        if !call["id"].is_null() {
            answer(host, &call, &Value::Null);
        }
        if call["method"] == methods::CHAT_PENDING
            && params["blocks"].as_array().is_some_and(Vec::is_empty)
        {
            return texts;
        }
    }
}

/// The user waits, and the message goes out by itself once the plan renewed,
/// with no second confirmation prompt while waiting.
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

    let texts = until_settled(&host, &mut rx).await;
    assert!(texts.contains("goes on by itself"), "{texts}");
    assert!(texts.contains("Open this block"), "{texts}");
    tokio::task::yield_now().await;
    assert!(
        rx.try_recv().is_err(),
        "no follow-up ui/confirm while waiting"
    );

    told.change(|plan| plan["answer"] = json!("now"));
    let texts = until_turn_ends(&host, &mut rx).await;
    assert!(texts.contains("The agent goes on."), "{texts}");
}

/// Paying is never the answer under the cursor, and opening the settled wait
/// block offers the override choices on demand.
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
    let block = card["params"]["chat"]["block"].as_u64().unwrap();
    assert_eq!(choices(&card), ["wait", "extra", "another", "stop"]);
    assert_eq!(card["params"]["defaultId"], "wait");
    answer(&host, &card, &json!({ "choice": "wait" }));

    let _ = until_settled(&host, &mut rx).await;
    chats.opened(&host, json!({ "tab": TAB, "block": block }));

    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    assert_eq!(choices(&card), ["keep_waiting", "extra", "another", "stop"]);
    assert_eq!(card["params"]["defaultId"], "keep_waiting");
    assert_eq!(card["params"]["cancelId"], "keep_waiting");
    assert_eq!(card["params"]["approveId"], Value::Null, "no approve key");
    answer(&host, &card, &json!({ "choice": "extra" }));
    let texts = until_turn_ends(&host, &mut rx).await;
    assert!(texts.contains("paid extra usage until"), "{texts}");
    assert_eq!(told.answered(), "extra");
}

/// Choosing "Keep waiting" or cancelling the on-demand prompt keeps the chat
/// waiting passively and resumes once the plan renews.
#[tokio::test]
async fn cancelling_or_keeping_the_wait_resumes_on_renewal() {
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
    let block = card["params"]["chat"]["block"].as_u64().unwrap();
    answer(&host, &card, &json!({ "choice": "wait" }));
    let _ = until_settled(&host, &mut rx).await;

    chats.opened(&host, json!({ "tab": TAB, "block": block }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    assert_eq!(choices(&card), ["keep_waiting", "now", "another", "stop"]);
    assert_eq!(card["params"]["defaultId"], "keep_waiting");
    assert_eq!(card["params"]["cancelId"], "keep_waiting");
    answer(&host, &card, &json!({ "choice": "keep_waiting" }));
    let (updated, _) = until(&host, &mut rx, methods::CHAT_UPDATE).await;
    answer(&host, &updated, &Value::Null);
    assert_eq!(told.answered(), "wait");

    chats.opened(&host, json!({ "tab": TAB, "block": block }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    answer(&host, &card, &json!({ "choice": null }));
    let (updated, _) = until(&host, &mut rx, methods::CHAT_UPDATE).await;
    answer(&host, &updated, &Value::Null);
    assert_eq!(told.answered(), "wait");

    told.change(|plan| plan["answer"] = json!("now"));
    let texts = until_turn_ends(&host, &mut rx).await;
    assert!(texts.contains("The agent goes on."), "{texts}");
}

/// Choosing "Stop waiting" on the on-demand prompt stops both the daemon and
/// the chat together.
#[tokio::test]
async fn stopping_from_the_wait_block_stops_the_daemon_too() {
    let (dir, told) = (tempfile::tempdir().unwrap(), Told::new(false));
    let calls = vec![
        ("agent/prompt", cut("")),
        ("plan/answer", told.answer()),
        ("plan/answer", told.answer()),
    ];
    told.daemon(dir.path(), calls);
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    let block = card["params"]["chat"]["block"].as_u64().unwrap();
    answer(&host, &card, &json!({ "choice": "wait" }));
    let _ = until_settled(&host, &mut rx).await;

    chats.opened(&host, json!({ "tab": TAB, "block": block }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    answer(&host, &card, &json!({ "choice": "stop" }));
    let (back, _) = until(&host, &mut rx, methods::UI_INPUT_RESTORE).await;
    assert_eq!(back["params"]["text"], "go");
    assert_eq!(told.answered(), "stop");
    assert!(!chats.lock()[&INPUT].outbox.is_running());
}

/// Closing the chat tab while waiting ends local waiting cleanly without
/// sending `plan/answer` to the daemon.
#[tokio::test]
async fn closing_a_waiting_chat_leaves_the_daemon_waiting() {
    let (dir, told) = (tempfile::tempdir().unwrap(), Told::new(false));
    let calls = vec![("agent/prompt", cut("")), ("plan/answer", told.answer())];
    told.daemon(dir.path(), calls);
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    answer(&host, &card, &json!({ "choice": "wait" }));
    let _ = until_settled(&host, &mut rx).await;

    chats.closed(json!({ "input": INPUT }));
    let (updated, _) = until(&host, &mut rx, methods::CHAT_UPDATE).await;
    answer(&host, &updated, &Value::Null);
    assert!(chats.lock().is_empty());
    assert_eq!(told.answered(), "wait");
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
