//! A call that waits for the user (decision `0049`), as `agent/list` tells
//! it. The user's answer names its hash, so it is about what they read.

use collective::team::Call;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::review::hex;

/// The call in the params of an `agent/confirm`, whose texts have no hidden
/// characters any more.
pub(crate) fn call_of(params: &Value) -> Option<Call> {
    let text = |name: &str| params[name].as_str().map(str::to_owned);
    Some(Call {
        tool: text("tool")?,
        summary: text("summary")?,
        input: text("input")?,
        reason: text("reason")?,
    })
}

/// Changes with anything the user reads of `call`.
pub(crate) fn call_hash(call: &Call) -> String {
    let whole = json!([call.tool, call.summary, call.input, call.reason]);
    hex(&Sha256::digest(whole.to_string().as_bytes()))
}

pub(crate) fn call_json(call: &Call) -> Value {
    json!({
        "tool": call.tool,
        "summary": call.summary,
        "input": call.input,
        "reason": call.reason,
        "hash": call_hash(call),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_is_kept_and_an_answer_is_for_it_too() {
        let mut params = json!({
            "tool": "Bash", "summary": "ls", "input": "{}", "reason": "To see the files."
        });
        let call = call_of(&params).unwrap();
        let listed = call_json(&call);
        assert_eq!(listed["reason"], "To see the files.");
        params["reason"] = json!("");
        let other = call_json(&call_of(&params).unwrap());
        assert_ne!(listed["hash"], other["hash"]);
    }
}
