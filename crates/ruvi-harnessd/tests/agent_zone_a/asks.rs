//! Tool asks of an agent reach the client of its turn.

use std::time::Duration;

use ruvi_harnessd::peer::{AGENT_CONFIRM, PeerAsk};
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::{ASK_PROMPT, BACKEND, Fixture, call};

/// The client end of a connection: answers every ask with `allow`.
pub struct FakeClient {
    pub allow: bool,
    pub asked: Vec<Value>,
}

impl PeerAsk for FakeClient {
    fn ask(&mut self, method: &str, params: &Value, _timeout: Duration) -> Option<Value> {
        assert_eq!(method, AGENT_CONFIRM);
        self.asked.push(params.clone());
        Some(json!({ "allow": self.allow }))
    }

    fn notify(&mut self, _method: &str, _params: &Value) {}
}

/// Prompts with [`ASK_PROMPT`]; returns the agent's reply and what was asked.
fn ask_turn(sup: &Supervisor, fx: &Fixture, id: &str, extra: &Value) -> (String, Vec<Value>) {
    let mut params = json!({ "repoPath": fx.repo, "id": id, "prompt": ASK_PROMPT });
    params
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let mut client = FakeClient {
        allow: true,
        asked: Vec::new(),
    };
    let msg = json!({ "jsonrpc": "2.0", "id": 3, "method": "agent/prompt", "params": params });
    let resp = sup.handle_request_with(&msg, Some(&mut client)).unwrap();
    let text = resp["result"]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    (text, client.asked)
}

pub fn tool_asks_reach_the_client(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let started = call(
        &sup,
        "agent/start",
        &json!({ "repoPath": fx.repo, "backend": BACKEND }),
    )
    .unwrap();
    let id = started["agent"]["id"].as_str().unwrap().to_owned();

    let (text, asked) = ask_turn(&sup, fx, &id, &json!({ "confirm": true }));
    assert_eq!(text, "decision=allow");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["id"], id.as_str());
    assert_eq!(asked[0]["backend"], BACKEND);
    assert_eq!(asked[0]["tool"], "Bash");
    assert_eq!(asked[0]["summary"], "Run: ls");
    assert_eq!(asked[0]["input"], "{\"command\":\"ls\"}");

    let (text, asked) = ask_turn(&sup, fx, &id, &json!({}));
    assert_eq!(text, "decision=deny", "no confirm flag, no ask");
    assert_eq!(asked.len(), 0);

    let (text, asked) = ask_turn(&sup, fx, &id, &json!({ "confirm": true, "mode": "plan" }));
    assert_eq!(text, "decision=deny", "plan mode runs no tools");
    assert_eq!(asked.len(), 0);

    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    println!("test tool_asks_reach_the_client ... ok");
}
