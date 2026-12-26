//! What an agent of a team asks the user for (harness decision `0049`).

use ruvi_harnessd::agent_shell::TOOL_SHELL;
use ruvi_plugin_sdk::protocol::{ChatBlockRef, UiConfirmParams};
use serde_json::json;

use crate::confirm::{self, DENY, TITLE_LIMIT};
use crate::team_list::Ask;

/// `run a command`, `use 2 tools`: what the calls of `asks` would do.
pub fn asked(asks: &[Ask]) -> String {
    let (does, what) = if asks.iter().all(|ask| ask.tool == TOOL_SHELL) {
        ("run", "command")
    } else {
        ("use", "tool")
    };
    match asks.len() {
        0 | 1 => format!("{does} a {what}"),
        many => format!("{does} {many} {what}s"),
    }
}

/// `Allow shell? ls`, when that fits in the title of a question.
fn one_line(ask: &Ask) -> Option<String> {
    let Ask { tool, summary, .. } = ask;
    let line = format!("Allow {tool}? {summary}");
    let fits = line.chars().count() <= TITLE_LIMIT && !summary.contains(char::is_control);
    (fits && !summary.is_empty() && summary != tool).then_some(line)
}

/// The question about `ask` in block `at` of its agent's chat. `None` when
/// Ruvi can't show all of it, and then nobody can say yes.
///
/// It has no choice for a chat that closes: that is no answer, and the call
/// goes on waiting.
pub fn card(ask: &Ask, at: ChatBlockRef) -> Option<UiConfirmParams> {
    let Ask {
        tool,
        summary,
        input,
        ..
    } = ask;
    let whole = json!({ "tool": tool, "summary": summary, "input": input });
    let mut params = UiConfirmParams {
        cancel_id: None,
        default_id: Some(DENY.to_owned()),
        ..confirm::card(&whole, at)?
    };
    if let Some(line) = one_line(ask) {
        params.title = line;
        params.message = format!("Input: {input}");
    }
    Some(params)
}

/// The same in the block, before and after the answer.
pub fn words(ask: &Ask) -> String {
    let Ask { tool, summary, .. } = ask;
    let first = one_line(ask).unwrap_or_else(|| format!("Allow {tool}?\n{summary}"));
    format!("{first}\nInput: {}", ask.input)
}

#[cfg(test)]
#[path = "team_asks_tests.rs"]
mod tests;
