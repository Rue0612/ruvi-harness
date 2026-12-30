//! Outcome formatting helpers for `:harness` commands.

use ruvi_harnessd::worktrees::AgentWorktree;

use super::Outcome;

/// One-line summary of the agent worktrees.
pub(super) fn list_text(list: &[AgentWorktree]) -> String {
    if list.is_empty() {
        return "no agent worktrees".to_owned();
    }
    let items: Vec<String> = list
        .iter()
        .map(|w| {
            if w.missing {
                format!("{} (worktree gone, branch kept)", w.id)
            } else {
                w.id.clone()
            }
        })
        .collect();
    items.join(", ")
}

pub(super) fn branch_stays(id: &str, branch: &str, why: &str) -> String {
    format!("{id}: removed, but its branch `{branch}` stays: {why}")
}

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
