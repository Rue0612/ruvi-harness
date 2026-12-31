//! A conversation that the provider lost: nothing goes to the agent again
//! before the user's yes, and then a new one is told the chat (decision
//! `0138`).

use std::io::Write as _;

use ruvi_harnessd::backend::driver::CONVERSATION_LOST;
use ruvi_harnessd::project_chat::PROJECT_CHAT;
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::saved_chats::{ask, on};
use super::{Fixture, call, start_agent};

/// Prompt of a conversation that is gone when it is resumed. A new one says
/// what it was told.
pub const LOST_PROMPT: &str = "do you still know";
const BEFORE: &str = "the first question";

/// Whether the fake driver no longer has the conversation. Runs in the agent.
pub fn is_lost(msg: &Value, opened: &Value) -> bool {
    msg["params"]["prompt"] == LOST_PROMPT && opened["resumeSessionId"].is_string()
}

/// Says so. Runs in the agent.
pub fn refuse(out: &mut std::io::Stdout, id: Option<&Value>) {
    let error = json!({ "code": CONVERSATION_LOST, "message": "gone" });
    let answer = json!({ "jsonrpc": "2.0", "id": id, "error": error });
    writeln!(out, "{answer}").unwrap();
    out.flush().unwrap();
}

fn prompt(sup: &Supervisor, fx: &Fixture, id: &str) -> Result<String, String> {
    let params = json!({ "repoPath": fx.repo, "id": id, "prompt": LOST_PROMPT });
    let turn = call(sup, "agent/prompt", &params)?;
    Ok(turn["text"].as_str().unwrap().to_owned())
}

pub fn a_lost_conversation_goes_on_after_a_yes() {
    let fx = &Fixture::new();
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let agent = start_agent(&sup, fx);
    ask(&sup, fx, PROJECT_CHAT);
    ask(&sup, fx, &agent);
    on(&sup, fx, "agent/stop", &agent).unwrap();
    on(&sup, fx, "chat/continue", &agent).unwrap();
    for id in [PROJECT_CHAT, &agent] {
        let said = json!({ "writer": "tab", "block": 1, "kind": "user", "text": BEFORE });
        let answer = json!({ "writer": "tab", "block": 2, "kind": "agent", "text": "yes" });
        let params = json!({ "repoPath": fx.repo, "id": id, "blocks": [said, answer] });
        assert_eq!(call(&sup, "chat/save", &params).unwrap()["saved"], true);
        for _ in 0..2 {
            let lost = prompt(&sup, fx, id).unwrap_err();
            assert!(lost.contains("no longer has"), "{lost}");
        }
        on(&sup, fx, "chat/start_over", id).unwrap();
        let told = prompt(&sup, fx, id).unwrap();
        assert!(told.contains(BEFORE), "{told}");
    }
    on(&sup, fx, "agent/stop", &agent).unwrap();
    println!("test a_lost_conversation_goes_on_after_a_yes ... ok");
}
