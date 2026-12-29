//! What becomes of a message sent while a turn runs.

use std::sync::mpsc::{Sender, channel};

use super::*;

/// An `agent/prompt` that must carry `text` and ends with `result` once
/// `go` is told.
fn held(text: &'static str, result: Value) -> (Sender<()>, (&'static str, Handler)) {
    let (go, wait) = channel::<()>();
    let handler: Handler = Box::new(move |request, writer| {
        assert_eq!(request["params"]["prompt"], text);
        wait.recv().unwrap();
        reply(writer, request, &result);
    });
    (go, ("agent/prompt", handler))
}

fn ended(reason: &str) -> Value {
    json!({ "report": { "stop_reason": reason } })
}

/// Takes the next call, which must change a block, and returns its text.
async fn updated(host: &Host, rx: &mut mpsc::UnboundedReceiver<Value>) -> String {
    let (method, params) = shown(host, rx).await;
    assert_eq!(method, methods::CHAT_UPDATE, "{params}");
    params["text"].as_str().unwrap().to_owned()
}

/// Sends `first`, then `second` while the first turn runs.
async fn send_two(host: &Host, rx: &mut mpsc::UnboundedReceiver<Value>, chats: &Chats) {
    chats.submit(host, json!({ "input": INPUT, "text": "first" }));
    assert_eq!(turn_start(host, rx, &json!([])).await, "first");
    chats.submit(host, json!({ "input": INPUT, "text": "second" }));
    assert_eq!(block(host, rx, "notice").await, "waiting: second");
}

#[tokio::test]
async fn a_message_sent_mid_turn_goes_when_the_turn_ends() {
    let dir = tempfile::tempdir().unwrap();
    let (first, one) = held("first", ended("end_turn"));
    let (second, two) = held("second", ended("end_turn"));
    let served = daemon(dir.path(), vec![one, two]);
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    send_two(&host, &mut rx, &chats).await;
    first.send(()).unwrap();
    block(&host, &mut rx, "turn_meta").await;
    let mut sent = Vec::new();
    // The diagnostics read and the chat's calls come in either order.
    for _ in 0..3 {
        let message = rx.recv().await.unwrap();
        if message["method"] == methods::EDITOR_DIAGNOSTICS {
            answer(&host, &message, &json!({ "diagnostics": [] }));
        } else {
            answer(&host, &message, &Value::Null);
            let params = &message["params"];
            let text = params["text"].as_str();
            let text = text.or_else(|| params["blocks"][0]["text"].as_str());
            sent.push(text.unwrap().to_owned());
        }
    }
    assert_eq!(sent, ["queued message, sent below", "second"]);
    second.send(()).unwrap();
    block(&host, &mut rx, "turn_meta").await;
    served.join().unwrap();
}

/// A turn that was stopped or failed takes no message after it: the text
/// stays in the chat and goes back to the box.
#[tokio::test]
async fn a_waiting_message_comes_back_when_the_turn_does_not_finish() {
    let dir = tempfile::tempdir().unwrap();
    let (first, one) = held("first", ended("cancelled"));
    let served = daemon(dir.path(), vec![one]);
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    send_two(&host, &mut rx, &chats).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "third" }));
    assert_eq!(block(&host, &mut rx, "notice").await, "waiting: third");
    first.send(()).unwrap();
    block(&host, &mut rx, "turn_meta").await;
    // The box and the chat are told from separate tasks, in either order.
    let (mut updates, mut back) = (Vec::new(), Value::Null);
    for _ in 0..3 {
        let message = rx.recv().await.unwrap();
        answer(&host, &message, &Value::Null);
        if message["method"] == methods::UI_INPUT_RESTORE {
            back = message["params"].clone();
        } else {
            updates.push(message["params"]["text"].clone());
        }
    }
    let why = "not sent, the turn was cancelled";
    assert_eq!(updates, [format!("{why}: second"), format!("{why}: third")]);
    assert_eq!(back, json!({ "input": INPUT, "text": "second\nthird" }));
    served.join().unwrap();
}

/// Closing the tab cancels the turn, and what waited is not sent: the saved
/// chat says so.
#[tokio::test]
async fn closing_mid_turn_cancels_and_sends_nothing_more() {
    let dir = tempfile::tempdir().unwrap();
    let (first, one) = held("first", ended("end_turn"));
    let cancel: Handler = Box::new(move |request, writer| {
        assert_eq!(request["params"], json!({ "repoPath": "/p", "id": ID }));
        reply(writer, request, &json!({ "cancelled": ID }));
        // Even a turn that finished first sends nothing to a closed chat.
        first.send(()).unwrap();
    });
    let served = daemon(dir.path(), vec![one, ("agent/cancel", cancel)]);
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    send_two(&host, &mut rx, &chats).await;
    chats.closed(json!({ "input": INPUT }));
    assert!(chats.lock().is_empty());
    block(&host, &mut rx, "turn_meta").await;
    assert_eq!(
        updated(&host, &mut rx).await,
        "not sent, the chat was closed: second"
    );
    served.join().unwrap();
    assert!(rx.is_empty());
}

/// Queued messages with images show an attachment indicator and preserve their
/// images in `ui/input/restore` when the running turn does not finish.
#[tokio::test]
async fn waiting_messages_show_image_indicator_and_restore_images() {
    let dir = tempfile::tempdir().unwrap();
    let (first, one) = held("first", ended("cancelled"));
    let served = daemon(dir.path(), vec![one]);
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "first" }));
    assert_eq!(turn_start(&host, &mut rx, &json!([])).await, "first");
    chats.submit(
        &host,
        json!({ "input": INPUT, "text": "", "images": ["/tmp/a.png"] }),
    );
    assert_eq!(block(&host, &mut rx, "notice").await, "waiting: [1 image]");
    chats.submit(
        &host,
        json!({ "input": INPUT, "text": "check", "images": ["/tmp/b.png", "/tmp/c.png"] }),
    );
    assert_eq!(
        block(&host, &mut rx, "notice").await,
        "waiting: check [2 images]"
    );
    first.send(()).unwrap();
    block(&host, &mut rx, "turn_meta").await;
    let (mut updates, mut back) = (Vec::new(), Value::Null);
    for _ in 0..3 {
        let message = rx.recv().await.unwrap();
        answer(&host, &message, &Value::Null);
        if message["method"] == methods::UI_INPUT_RESTORE {
            back = message["params"].clone();
        } else {
            updates.push(message["params"]["text"].clone());
        }
    }
    let why = "not sent, the turn was cancelled";
    assert_eq!(
        updates,
        [
            format!("{why}: [1 image]"),
            format!("{why}: check [2 images]")
        ]
    );
    assert_eq!(
        back,
        json!({
            "input": INPUT,
            "text": "check",
            "images": ["/tmp/a.png", "/tmp/b.png", "/tmp/c.png"],
        })
    );
    served.join().unwrap();
}
