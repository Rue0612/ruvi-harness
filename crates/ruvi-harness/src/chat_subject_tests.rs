//! Messages to the project's chat about one goal.

use super::*;
use crate::chat::subject::Subject;

fn goal() -> Subject {
    Subject {
        id: "goal-1".to_owned(),
        name: "Save big\nfiles faster".to_owned(),
    }
}

/// The parameters of the turn of `message`, and the block that Ruvi got.
async fn sent(message: Value) -> (Value, Value) {
    let dir = tempfile::tempdir().unwrap();
    let (tx, asked) = std::sync::mpsc::channel();
    let served = daemon(
        dir.path(),
        vec![(
            "agent/prompt",
            Box::new(move |request, writer| {
                tx.send(request["params"].clone()).unwrap();
                reply(writer, request, &json!({ "text": "ok" }));
            }),
        )],
    );
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    let its = target(dir.path());
    let talk = {
        let (host, chats) = (host.clone(), chats.clone());
        tokio::spawn(async move { chats.talk_about(&host, &its, goal()).await })
    };
    let line = expect(&mut rx, "ui/input/subject").await;
    assert_eq!(
        line["params"],
        json!({ "input": INPUT, "subject": { "id": "goal-1", "label": "GOAL",
            "text": "Save big files faster", "without": "talk about the whole project" } })
    );
    answer(&host, &line, &Value::Null);
    talk.await.unwrap();

    chats.submit(&host, message);
    let block = loop {
        let call = rx.recv().await.unwrap();
        answer(&host, &call, &json!({ "diagnostics": [] }));
        let block = &call["params"]["blocks"][0];
        if block["kind"] == "user" {
            break block.clone();
        }
    };
    let turn = tokio::spawn(async move {
        while let Some(call) = rx.recv().await {
            answer(&host, &call, &json!({ "diagnostics": [] }));
        }
    });
    let params = tokio::task::spawn_blocking(move || asked.recv().unwrap());
    let params = params.await.unwrap();
    turn.abort();
    served.join().unwrap();
    (params, block)
}

#[tokio::test]
async fn a_message_about_a_goal_names_it_to_the_daemon_and_over_its_text() {
    let message = json!({ "input": INPUT, "text": "What is missing?", "subject": "goal-1" });
    let (params, block) = sent(message).await;
    assert_eq!(params["goal"], "goal-1");
    assert_eq!(params["prompt"], "What is missing?", "the words alone");
    assert_eq!(
        block["subject"],
        json!({ "label": "GOAL", "text": "Save big files faster" })
    );
    assert_eq!(block["text"], "What is missing?");
}

/// Ruvi dropped the line, so the message is about the whole project.
#[tokio::test]
async fn a_message_after_the_goal_was_dropped_names_none() {
    let (params, block) = sent(json!({ "input": INPUT, "text": "And the rest?" })).await;
    assert_eq!(params["goal"], Value::Null);
    assert_eq!(block["subject"], Value::Null);
}

#[tokio::test]
async fn an_older_ruvi_is_told_to_update() {
    let dir = tempfile::tempdir().unwrap();
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    let its = target(dir.path());
    tokio::spawn({
        let host = host.clone();
        async move { chats.talk_about(&host, &its, goal()).await }
    });
    let line = expect(&mut rx, "ui/input/subject").await;
    let error = json!({ "code": METHOD_NOT_FOUND, "message": "unknown" });
    host.complete(&json!({ "jsonrpc": "2.0", "id": line["id"], "error": error }));
    let told = expect(&mut rx, methods::UI_NOTIFY).await;
    let told = told["params"]["message"].as_str().unwrap();
    assert!(told.contains("0141"), "{told}");
}
