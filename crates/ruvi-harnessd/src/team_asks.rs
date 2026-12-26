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
    })
}

/// Changes with anything the user reads of `call`.
pub(crate) fn call_hash(call: &Call) -> String {
    let whole = json!([call.tool, call.summary, call.input]);
    hex(&Sha256::digest(whole.to_string().as_bytes()))
}

pub(crate) fn call_json(call: &Call) -> Value {
    json!({
        "tool": call.tool,
        "summary": call.summary,
        "input": call.input,
        "hash": call_hash(call),
    })
}
