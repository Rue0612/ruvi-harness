//! The card of a chat whose agent's sign-in ended.

use ruvi_harnessd::supervisor::NOT_SIGNED_IN;

use super::*;

const VIEW: u64 = 9;

/// Answers with the account of the agent `claude`.
fn has_agent(request: &Value, writer: &mut UnixStream) {
    let agent = json!({ "id": ID, "repoRoot": "/p", "backend": "claude" });
    reply(writer, request, &json!({ "agents": [agent] }));
}

fn has_sign_in(request: &Value, writer: &mut UnixStream) {
    let one = json!({ "agent": "claude", "name": "Claude", "program": "Claude Code",
        "account": null, "keptIn": "/kept" });
    reply(writer, request, &json!({ "signIns": [one] }));
}

fn signs_in(request: &Value, writer: &mut UnixStream) {
    reply(writer, request, &json!({ "account": { "name": "me" } }));
}

/// A turn that wrote `said` before the daemon found no login.
fn signed_out(said: &'static str) -> Handler {
    Box::new(move |request, writer| {
        if !said.is_empty() {
            let params = json!({ "id": ID, "turn": 1, "kind": "text", "text": said });
            let note = json!({ "jsonrpc": "2.0", "method": "agent/output", "params": params });
            writeln!(writer, "{note}").unwrap();
        }
        let error = json!({ "code": NOT_SIGNED_IN, "message": "ended" });
        let answer = json!({ "jsonrpc": "2.0", "id": request["id"], "error": error });
        writeln!(writer, "{answer}").unwrap();
    })
}

/// A turn that must be asked `prompt`, and ends well.
pub(super) fn asked(prompt: &'static str) -> Handler {
    Box::new(move |request, writer| {
        assert_eq!(request["params"]["prompt"], prompt);
        let result = json!({ "report": { "stop_reason": "end_turn" } });
        reply(writer, request, &result);
    })
}

/// Answers every call until one of `method`, which it returns unanswered,
/// and keeps the texts that the chat was given meanwhile.
pub(super) async fn until(
    host: &Host,
    rx: &mut mpsc::UnboundedReceiver<Value>,
    method: &str,
) -> (Value, String) {
    let mut texts = String::new();
    loop {
        let call = rx.recv().await.unwrap();
        if call["method"] == method {
            return (call, texts);
        }
        let result = match call["method"].as_str().unwrap() {
            methods::EDITOR_DIAGNOSTICS => json!({ "diagnostics": [] }),
            methods::UI_OPEN => json!({ "view": VIEW }),
            _ => Value::Null,
        };
        let params = &call["params"];
        for text in [&params["text"], &params["blocks"][0]["text"]] {
            texts.push_str(text.as_str().unwrap_or_default());
            texts.push('\n');
        }
        if !call["id"].is_null() {
            answer(host, &call, &result);
        }
    }
}

/// Everything the chat is given until its turn ends.
pub(super) async fn until_turn_ends(
    host: &Host,
    rx: &mut mpsc::UnboundedReceiver<Value>,
) -> String {
    let mut texts = String::new();
    while !texts.contains("turn ended") {
        let (call, more) = until(host, rx, methods::CHAT_APPEND).await;
        answer(host, &call, &Value::Null);
        texts.push_str(&more);
        texts.push_str(call["params"]["blocks"][0]["text"].as_str().unwrap());
        texts.push('\n');
    }
    texts
}

/// The message goes out again by itself once the user signed in from the card.
#[tokio::test]
async fn signing_in_from_the_card_sends_the_message() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![
            ("agent/prompt", signed_out("")),
            ("agent/list", Box::new(has_agent)),
            ("sign_in/list", Box::new(has_sign_in)),
            ("sign_in/list", Box::new(has_sign_in)),
            ("sign_in/start", Box::new(signs_in)),
            ("agent/prompt", asked("go")),
        ],
    );
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, before) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    let shown = &card["params"];
    assert_eq!(shown["title"], "Your Claude sign-in ended");
    assert_eq!(shown["chat"], json!({ "tab": TAB, "block": 2 }));
    assert_eq!(shown["defaultId"], "again");
    assert!(!before.contains("error"), "{before}");
    answer(&host, &card, &json!({ "choice": "again" }));
    let (close, _) = until(&host, &mut rx, methods::UI_CLOSE).await;
    assert_eq!(close["params"], json!({ "view": VIEW }));
    answer(&host, &close, &Value::Null);
    let texts = until_turn_ends(&host, &mut rx).await;
    assert!(texts.contains("your message went out"), "{texts}");
    served.join().unwrap();
}

/// A no gives the message back, with those that waited for the turn.
#[tokio::test]
async fn a_message_not_sent_goes_back_to_the_box() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![
            ("agent/prompt", signed_out("")),
            ("agent/list", Box::new(has_agent)),
            ("sign_in/list", Box::new(has_sign_in)),
        ],
    );
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "then stop" }));
    answer(&host, &card, &json!({ "choice": "later" }));
    let (back, _) = until(&host, &mut rx, methods::UI_INPUT_RESTORE).await;
    assert_eq!(back["params"]["text"], "go\nthen stop");
    assert!(!chats.lock()[&INPUT].outbox.is_running());
    served.join().unwrap();
}

/// Signing in anywhere ends the card, and an agent that had started to work
/// goes on instead of hearing the message twice.
#[tokio::test]
async fn an_agent_cut_midway_goes_on_after_a_sign_in_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![
            ("agent/prompt", signed_out("Looking.")),
            ("agent/list", Box::new(has_agent)),
            ("sign_in/list", Box::new(has_sign_in)),
            ("sign_in/list", Box::new(has_sign_in)),
            ("sign_in/start", Box::new(signs_in)),
            ("agent/prompt", asked("Go on where you stopped.")),
        ],
    );
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    let message = card["params"]["message"].as_str().unwrap();
    assert!(message.contains("It goes on"), "{message}");
    assert_eq!(card["params"]["approveId"], Value::Null, "no approve key");
    let (window, ruvi) = (chats.sign_ins.clone(), host.clone());
    let socket = dir.path().join(DEFAULT_SOCKET_NAME);
    let elsewhere =
        tokio::spawn(async move { window.sign_in(&ruvi, socket.into(), "claude").await });
    let texts = until_turn_ends(&host, &mut rx).await;
    assert!(texts.contains("the agent goes on"), "{texts}");
    elsewhere.await.unwrap();
    served.join().unwrap();
}

fn missing_hosts(request: &Value, writer: &mut UnixStream) {
    let one = json!({
        "agent": "claude", "name": "Claude", "program": "Claude Code",
        "account": null, "missing": ["login.example.com"], "keptIn": "/kept"
    });
    reply(writer, request, &json!({ "signIns": [one] }));
}

fn sign_in_fails(request: &Value, writer: &mut UnixStream) {
    let error = json!({ "code": -32000, "message": "provider unreachable" });
    let answer = json!({ "jsonrpc": "2.0", "id": request["id"], "error": error });
    writeln!(writer, "{answer}").unwrap();
}

/// Failed sign-in keeps the error float visible without stacking `UI_CONFIRM`;
/// closing the float re-prompts, and choosing Not now restores the message.
#[tokio::test]
async fn failed_sign_in_waits_for_float_dismissal_before_reprompting() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![
            ("agent/prompt", signed_out("")),
            ("agent/list", Box::new(has_agent)),
            ("sign_in/list", Box::new(has_sign_in)),
            ("sign_in/list", Box::new(has_sign_in)),
            ("sign_in/start", Box::new(sign_in_fails)),
        ],
    );
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    answer(&host, &card, &json!({ "choice": "again" }));

    // Wait for the error float to finish updating after `sign_in/start` fails.
    let mut saw_error = false;
    while !saw_error {
        let (update, _) = until(&host, &mut rx, methods::UI_UPDATE).await;
        answer(&host, &update, &Value::Null);
        saw_error = update["params"]
            .to_string()
            .contains("provider unreachable");
    }
    // No second UI_CONFIRM may be opened while the error float is open.
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert!(
        rx.try_recv().is_err(),
        "must not stack UI_CONFIRM over open error float"
    );

    // Dismissing the float unblocks `ask_to_sign_in` to show UI_CONFIRM again.
    chats.sign_ins.closed(&json!({ "view": VIEW }));
    let (second_card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    answer(&host, &second_card, &json!({ "choice": "later" }));
    let (back, _) = until(&host, &mut rx, methods::UI_INPUT_RESTORE).await;
    assert_eq!(back["params"]["text"], "go");
    served.join().unwrap();
}

/// Missing `egress_hosts` keeps the instructions float visible without
/// stacking `UI_CONFIRM` until the user closes it.
#[tokio::test]
async fn missing_egress_hosts_waits_for_float_dismissal() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![
            ("agent/prompt", signed_out("")),
            ("agent/list", Box::new(has_agent)),
            ("sign_in/list", Box::new(missing_hosts)),
            ("sign_in/list", Box::new(missing_hosts)),
        ],
    );
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    answer(&host, &card, &json!({ "choice": "again" }));

    let (opened, _) = until(&host, &mut rx, methods::UI_OPEN).await;
    assert!(opened["params"].to_string().contains("egress_hosts"));
    answer(&host, &opened, &json!({ "view": VIEW }));

    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert!(
        rx.try_recv().is_err(),
        "must not stack UI_CONFIRM over missing egress_hosts float"
    );

    chats.sign_ins.closed(&json!({ "view": VIEW }));
    let (second_card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    answer(&host, &second_card, &json!({ "choice": "later" }));
    let (back, _) = until(&host, &mut rx, methods::UI_INPUT_RESTORE).await;
    assert_eq!(back["params"]["text"], "go");
    served.join().unwrap();
}
