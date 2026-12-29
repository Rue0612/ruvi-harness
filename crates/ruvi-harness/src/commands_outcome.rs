//! What a finished turn answers to `:harness prompt`.

use super::Outcome;

/// What an `agent/prompt` answer shows: the agent's reply, or why it ended.
#[cfg(unix)]
pub(super) fn prompt_outcome(id: &str, res: &serde_json::Value) -> Outcome {
    if res["proxyKilled"].as_bool() == Some(true) {
        return Outcome::warn(format!(
            "{id}: the egress proxy cut the agent off because a secret tried to leave the sandbox"
        ));
    }
    let text = res["text"].as_str().unwrap_or_default().trim();
    let reason = res["report"]["stop_reason"].as_str().unwrap_or("done");
    let mut outcome = if text.is_empty() {
        Outcome::info(format!("{id}: turn ended ({reason})"))
    } else {
        Outcome::info(format!("{id}: {text}"))
    };
    if let Some(problem) = res["quotaProblem"].as_str() {
        outcome = Outcome::warn(format!("{}; {problem}", outcome.message));
    }
    if let Some(warnings) = res["quotaWarnings"].as_array() {
        for warning in warnings.iter().filter_map(serde_json::Value::as_str) {
            outcome = Outcome::warn(format!("{}; {warning}", outcome.message));
        }
    }
    outcome
}
