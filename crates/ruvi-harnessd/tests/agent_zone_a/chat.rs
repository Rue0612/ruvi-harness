//! `chat_read` end to end: an agent reads what the user marked in its own
//! chat for this turn, and nothing else.

use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::{BACKEND, Fixture, call};

/// Prompt that makes the fake driver read the first marked message.
pub const CHAT_PROMPT: &str = "read what the user marked";
/// Answer when the turn's prompt marked nothing.
const NOTHING_MARKED: &str = "chat_read: the user marked 0 message(s) this turn";

pub fn start(sup: &Supervisor, fx: &Fixture) -> String {
    let params = json!({ "repoPath": fx.repo, "backend": BACKEND });
    let started = call(sup, "agent/start", &params).unwrap();
    started["agent"]["id"].as_str().unwrap().to_owned()
}

/// The marks reach the agent they were sent to and last one turn; another
/// agent never sees them.
pub fn an_agent_reads_only_its_own_marks(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let (marked, other) = (start(&sup, fx), start(&sup, fx));
    let read = |id: &str, marks: Value| {
        let params =
            json!({ "repoPath": fx.repo, "id": id, "prompt": CHAT_PROMPT, "marked": marks });
        call(&sup, "agent/prompt", &params).unwrap()["text"].clone()
    };

    let marks = json!([{ "name": "a note from the harness", "text": "hello" }]);
    assert_eq!(read(&marked, marks), "1. a note from the harness\nhello");
    assert_eq!(read(&other, json!([])), NOTHING_MARKED);
    assert_eq!(read(&marked, json!([])), NOTHING_MARKED);

    for id in [marked, other] {
        let params = json!({ "repoPath": fx.repo, "id": id });
        call(&sup, "agent/stop", &params).unwrap();
    }
    println!("test an_agent_reads_only_its_own_marks ... ok");
}
