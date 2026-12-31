//! A message that replies to marked blocks.

use super::*;
use std::path::Path;

const ANSWER: &str = "the last answer";

/// Submits `text` as a reply to `marked` and returns the `agent/prompt`
/// parameters.
async fn prompt_of(chats: &Chats, host: &Host, dir: &Path, marked: Value) -> Value {
    let (tx, rx) = std::sync::mpsc::channel();
    let served = daemon(
        dir,
        vec![(
            "agent/prompt",
            Box::new(move |request, writer| {
                tx.send(request["params"].clone()).unwrap();
                reply(writer, request, &json!({ "text": "ok" }));
            }),
        )],
    );
    chats.submit(
        host,
        json!({ "input": INPUT, "text": "why?", "marked": marked }),
    );
    let params = tokio::task::spawn_blocking(move || rx.recv().unwrap());
    let params = params.await.unwrap();
    served.join().unwrap();
    params
}

/// Answers Ruvi's calls in the background until the turn ends, and gives the
/// notices shown by then: the chat's calls go out in order.
fn ruvi(
    host: &Host,
    mut rx: mpsc::UnboundedReceiver<Value>,
) -> tokio::task::JoinHandle<Vec<String>> {
    let host = host.clone();
    tokio::spawn(async move {
        let mut notices = Vec::new();
        loop {
            let call = rx.recv().await.unwrap();
            answer(&host, &call, &json!({ "diagnostics": [] }));
            let block = &call["params"]["blocks"][0];
            match block["kind"].as_str() {
                Some("notice") => notices.push(block["text"].as_str().unwrap().to_owned()),
                Some("turn_meta") => return notices,
                _ => {}
            }
        }
    })
}

/// The agent gets the names ahead of the user's words, and the texts beside
/// them.
#[tokio::test]
async fn marked_messages_go_with_the_users_message() {
    let dir = tempfile::tempdir().unwrap();
    let (host, rx, chats) = open_chat(dir.path()).await;
    let notices = ruvi(&host, rx);
    let feed = chats.lock()[&INPUT].feed.clone();
    feed.show(ChatOut::Stream(ANSWER.to_owned()));

    let params = prompt_of(&chats, &host, dir.path(), json!([1])).await;
    assert_eq!(
        params["prompt"],
        "The user replies to these messages of your chat; chat_read shows one by its number:\n\
         1. your last message in this chat\n\n\
         The user's message follows.\n\nwhy?"
    );
    let sent = json!([{ "name": "your last message in this chat", "text": ANSWER }]);
    assert_eq!(params["marked"], sent);
    assert_eq!(notices.await.unwrap(), [] as [&str; 0]);
}

/// A mark the agent does not get is told to the user, never dropped in
/// silence.
#[tokio::test]
async fn a_mark_that_is_gone_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let (host, rx, chats) = open_chat(dir.path()).await;
    let notices = ruvi(&host, rx);
    let params = prompt_of(&chats, &host, dir.path(), json!([99])).await;
    assert_eq!(params["prompt"], "why?");
    assert_eq!(params["marked"], Value::Null);
    let told =
        "marked: 1 marked message(s) did not reach the agent: too much text, or gone from the chat";
    assert_eq!(notices.await.unwrap(), [told]);
}
