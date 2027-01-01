//! Chat permission outcome tests: distinct status strings for user denial,
//! timeout (with `$/cancelRequest` sent to Ruvi), size-limit refusal, and host
//! RPC error.

use ruvi_harnessd::agent_team::{AGENT_TEAM, CHOICE};

use super::*;

type DialogResponder = Box<dyn FnOnce(&Host, &Value)>;

/// Runs one chat turn whose daemon asks `ask_params`, feeds `respond` when
/// `ui/confirm` arrives (or leaves the dialog unanswered when `None`), and
/// returns `(updated_permission_text, dialog_id, cancelled_id)`.
async fn run_permission_outcome(
    ask_params: Value,
    respond: Option<DialogResponder>,
) -> (String, Option<Value>, Option<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![(
            "agent/prompt",
            Box::new(move |request, writer| {
                let ask = json!({
                    "jsonrpc": "2.0",
                    "id": 91,
                    "method": "agent/confirm",
                    "params": ask_params,
                });
                writeln!(writer, "{ask}").unwrap();
                let mut line = String::new();
                BufReader::new(writer.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                let said: Value = serde_json::from_str(&line).unwrap();
                assert_ne!(said["result"]["allow"], true);
                reply(writer, request, &json!({ "text": "done" }));
            }),
        )],
    );
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    turn_start(&host, &mut rx, &json!([])).await;
    let (mut respond, mut dialog_id, mut cancelled, mut updated) = (respond, None, None, None);
    while updated.is_none() {
        let call = rx.recv().await.unwrap();
        match call["method"].as_str() {
            Some(methods::UI_CONFIRM) => {
                dialog_id = Some(call["id"].clone());
                if let Some(f) = respond.take() {
                    f(&host, &call);
                }
            }
            Some(ruvi_plugin_sdk::tokio::host::CANCEL_REQUEST) => {
                assert!(call.get("id").is_none(), "cancel must be a notification");
                cancelled = Some(call["params"]["id"].clone());
            }
            Some(methods::CHAT_UPDATE) => {
                answer(&host, &call, &Value::Null);
                updated = call["params"]["text"].as_str().map(str::to_owned);
            }
            _ => answer(&host, &call, &Value::Null),
        }
    }
    served.join().unwrap();
    (updated.unwrap(), dialog_id, cancelled)
}

#[tokio::test]
async fn permission_outcomes_render_distinct_status_and_cancel_on_timeout() {
    let ask = |input: &str, timeout: u64| {
        json!({
            "id": ID,
            "backend": "b",
            "tool": "shell",
            "summary": "ls",
            "input": input,
            "timeoutSecs": timeout,
        })
    };

    let (denied, dialog_id, cancel) = run_permission_outcome(
        ask("{}", 60),
        Some(Box::new(|h, d| answer(h, d, &json!({ "choice": "deny" })))),
    )
    .await;
    assert!(dialog_id.is_some());
    assert_eq!(denied, "Allow shell?\nls\ndenied by user");
    assert_eq!(cancel, None);

    let (timed_out, dialog_id, cancel) = run_permission_outcome(ask("{}", 0), None).await;
    assert_eq!(timed_out, "Allow shell?\nls\ntimed out after 0s");
    assert_eq!(cancel, dialog_id, "timeout must cancel the ui/confirm id");

    let (too_long, dialog_id, cancel) =
        run_permission_outcome(ask(&"x".repeat(2001), 60), None).await;
    assert_eq!(
        dialog_id, None,
        "over-limit prompt must not open ui/confirm"
    );
    assert!(
        too_long.starts_with("Allow shell?\nls\nrefused: input exceeded 1500-character limit"),
        "{too_long}"
    );
    assert!(
        too_long.contains("split it into smaller calls"),
        "{too_long}"
    );
    assert_eq!(cancel, None);

    let (rpc_err, dialog_id, cancel) = run_permission_outcome(
        ask("{}", 60),
        Some(Box::new(|h, d| {
            h.complete(&json!({
                "jsonrpc": "2.0",
                "id": d["id"],
                "error": { "code": -32010, "message": "ui unavailable" },
            }));
        })),
    )
    .await;
    assert!(dialog_id.is_some());
    assert_eq!(rpc_err, "Allow shell?\nls\nfailed: ui unavailable");
    assert_eq!(cancel, None);
}

/// Stopping the agent takes its question about a team away.
#[tokio::test]
async fn a_stopped_agents_team_question_goes() {
    let dir = tempfile::tempdir().unwrap();
    let served = daemon(
        dir.path(),
        vec![
            (
                "agent/prompt",
                Box::new(|request, writer| {
                    let ask = json!({ "jsonrpc": "2.0", "id": 92, "method": AGENT_TEAM,
                        "params": { "goal": "g", "tasks": 1, "timeoutSecs": 60 } });
                    writeln!(writer, "{ask}").unwrap();
                    let mut line = String::new();
                    BufReader::new(writer.try_clone().unwrap())
                        .read_line(&mut line)
                        .unwrap();
                    let said: Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(said["result"][CHOICE], Value::Null);
                    reply(writer, request, &json!({ "text": "done" }));
                }),
            ),
            (
                "agent/list",
                Box::new(|request, writer| reply(writer, request, &json!({ "agents": [] }))),
            ),
        ],
    );
    let (host, mut rx, chats) = open_chat(dir.path()).await;
    chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
    turn_start(&host, &mut rx, &json!([])).await;
    let (mut asked, mut gone) = (None, None);
    while gone.is_none() {
        let call = rx.recv().await.unwrap();
        match call["method"].as_str() {
            Some(methods::UI_CONFIRM) => asked = Some(call["id"].clone()),
            Some(ruvi_plugin_sdk::tokio::host::CANCEL_REQUEST) => {
                gone = Some(call["params"]["id"].clone());
            }
            _ => answer(&host, &call, &Value::Null),
        }
    }
    assert_eq!(gone, asked);
    // What the chat still sends as the turn ends.
    tokio::spawn(async move {
        while let Some(call) = rx.recv().await {
            answer(&host, &call, &Value::Null);
        }
    });
    tokio::task::spawn_blocking(move || served.join().unwrap())
        .await
        .unwrap();
}

/// An answer given in the window of everything that waits is the chat's: the
/// card goes, the chat says it and the daemon hears it, once.
#[tokio::test]
async fn an_answer_from_the_window_takes_the_card_away() {
    for allow in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let served = daemon(
            dir.path(),
            vec![(
                "agent/prompt",
                Box::new(move |request, writer| {
                    let ask = json!({ "jsonrpc": "2.0", "id": 93, "method": "agent/confirm",
                        "params": { "id": ID, "tool": "shell", "summary": "ls", "input": "{}",
                                    "timeoutSecs": 60 } });
                    writeln!(writer, "{ask}").unwrap();
                    let mut line = String::new();
                    BufReader::new(writer.try_clone().unwrap())
                        .read_line(&mut line)
                        .unwrap();
                    let said: Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(said["result"]["allow"], allow);
                    reply(writer, request, &json!({ "text": "done" }));
                }),
            )],
        );
        let (host, mut rx, chats) = open_chat(dir.path()).await;
        chats.submit(&host, json!({ "input": INPUT, "text": "go" }));
        turn_start(&host, &mut rx, &json!([])).await;
        let (mut asked, mut gone, mut shown) = (None, None, None);
        while shown.is_none() {
            let call = rx.recv().await.unwrap();
            match call["method"].as_str() {
                Some(methods::UI_CONFIRM) => {
                    asked = Some(call["id"].clone());
                    let [one] = &chats.questions.list()[..] else {
                        panic!("one question waits");
                    };
                    assert_eq!(one.agent.1, ID);
                    chats.questions.answer(one.number, allow).unwrap();
                }
                Some(ruvi_plugin_sdk::tokio::host::CANCEL_REQUEST) => {
                    gone = Some(call["params"]["id"].clone());
                }
                Some(methods::CHAT_UPDATE) => {
                    answer(&host, &call, &Value::Null);
                    shown = call["params"]["text"].as_str().map(str::to_owned);
                }
                _ => answer(&host, &call, &Value::Null),
            }
        }
        served.join().unwrap();
        assert!(asked.is_some() && gone == asked);
        let how = if allow {
            "allowed once"
        } else {
            "denied by user"
        };
        assert_eq!(shown.unwrap(), format!("Allow shell?\nls\n{how}"));
        assert_eq!(chats.questions.list(), []);
    }
}
