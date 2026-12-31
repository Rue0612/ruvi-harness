//! The card of a chat whose conversation the AI lost.

use ruvi_harnessd::supervisor::{AGENT_ERROR, CONVERSATION_LOST};

use super::signing_in::{asked, until, until_turn_ends};
use super::*;

fn fails(code: i64, why: &'static str) -> Handler {
    Box::new(move |request, writer| {
        let error = json!({ "code": code, "message": why });
        let answer = json!({ "jsonrpc": "2.0", "id": request["id"], "error": error });
        writeln!(writer, "{answer}").unwrap();
    })
}

fn starts_over(request: &Value, writer: &mut UnixStream) {
    assert_eq!(request["params"]["id"], ID);
    reply(writer, request, &json!({ "id": ID }));
}

/// The message is back in the box, and the chat says `why`. Which comes first
/// is not fixed.
async fn given_back(host: &Host, rx: &mut mpsc::UnboundedReceiver<Value>, why: &str) {
    let (back, mut texts) = until(host, rx, methods::UI_INPUT_RESTORE).await;
    assert_eq!(back["params"]["text"], "go");
    while !texts.contains(why) {
        let call = rx.recv().await.unwrap();
        texts.push_str(&call["params"].to_string());
        if !call["id"].is_null() {
            answer(host, &call, &Value::Null);
        }
    }
}

#[tokio::test]
async fn a_yes_starts_over_and_sends_the_message_again() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![
            ("agent/prompt", fails(CONVERSATION_LOST, "lost")),
            ("chat/start_over", Box::new(starts_over)),
            ("agent/prompt", asked("go")),
        ],
    );
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, before) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    let shown = &card["params"];
    assert_eq!(shown["title"], "The AI no longer has this conversation");
    assert_eq!(shown["chat"], json!({ "tab": TAB, "block": 2 }));
    assert_eq!(shown["approveId"], Value::Null, "no approve key");
    assert!(!before.contains("error"), "{before}");
    answer(&host, &card, &json!({ "choice": "go_on" }));
    let texts = until_turn_ends(&host, &mut rx).await;
    assert!(texts.contains("your message went out"), "{texts}");
    served.join().unwrap();
}

/// The daemon is asked nothing, so nothing goes to the AI.
#[tokio::test]
async fn a_no_gives_the_message_back() {
    let dir = tempfile::tempdir().unwrap();
    let lost = fails(CONVERSATION_LOST, "lost");
    let served = daemon(dir.path(), vec![("agent/prompt", lost)]);
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    answer(&host, &card, &json!({ "choice": "later" }));
    given_back(&host, &mut rx, "Nothing was sent").await;
    served.join().unwrap();
}

#[tokio::test]
async fn one_that_can_not_start_over_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![
            ("agent/prompt", fails(CONVERSATION_LOST, "lost")),
            ("chat/start_over", fails(AGENT_ERROR, "no such luck")),
        ],
    );
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    let (card, _) = until(&host, &mut rx, methods::UI_CONFIRM).await;
    answer(&host, &card, &json!({ "choice": "go_on" }));
    given_back(&host, &mut rx, "no such luck").await;
    served.join().unwrap();
}
