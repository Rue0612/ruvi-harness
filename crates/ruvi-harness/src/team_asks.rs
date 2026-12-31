//! What an agent of a team asks the user for (harness decision `0049`).

use ruvi_harnessd::agent_team_forms::TOOL_TEAM_FORM;
use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_plugin_sdk::protocol::{ChatBlockRef, ConfirmChoice, ConfirmKind, UiConfirmParams};
use serde_json::{Value, json};

use crate::confirm::{self, DENY, TITLE_LIMIT};
use crate::team_list::Ask;

/// Stands between the names and the contract in the summary of a new name.
const IN_CONTRACT: &str = " in contract ";
/// What the user owes an agent that asked for access.
pub const ASKS_ACCESS: &str = "answer its request for access";
/// Choice id that opens the chat of the agent that asks.
pub const OPEN_CHAT: &str = "open";
pub const OPEN_CHAT_LABEL: &str = "Open its chat";
/// Title of a question about new names that don't fit in one.
const NEW_NAME_TITLE: &str = "Allow a new name?";

/// Whether `ask` is about a new name in a contract (decision `0051`): its
/// summary says which, and what the contract is now.
pub fn is_new_name(ask: &Ask) -> bool {
    ask.tool == TOOL_TEAM_FORM
}

/// The signature that the form of `ask` has.
fn signature(ask: &Ask) -> String {
    let input: Value = serde_json::from_str(&ask.input).unwrap_or_default();
    input["signature"].as_str().unwrap_or(&ask.input).to_owned()
}

/// The first line of the summary of a new name, as a question, when that
/// fits in a title.
fn name_question(ask: &Ask) -> Option<String> {
    let line = format!("{}?", ask.summary.lines().next()?);
    (line.chars().count() <= TITLE_LIMIT).then_some(line)
}

/// What the pending list says of `ask`.
pub fn listed(ask: &Ask) -> String {
    let Ask { tool, summary, .. } = ask;
    if is_new_name(ask) {
        // Ruvi's list is narrow: the card says which contract.
        let line = summary.lines().next().unwrap_or_default();
        let names = line.split(IN_CONTRACT).next().unwrap_or(line);
        return format!("{names}?");
    }
    format!("Allow {tool}? {summary}")
}

/// The title of `ask` where it is shown whole: what it is about, in one line.
pub fn heading(ask: &Ask) -> String {
    if is_new_name(ask) {
        return format!("{}?", ask.summary.lines().next().unwrap_or_default());
    }
    format!("Allow {}?", ask.tool)
}

/// All that `ask` has besides its [`heading`], line by line: a label, and the
/// text.
pub fn body(ask: &Ask) -> Vec<(&'static str, String)> {
    let is_name = is_new_name(ask);
    let summary = ask.summary.lines().skip(usize::from(is_name));
    let mut lines: Vec<_> = summary.map(|line| ("", line.to_owned())).collect();
    let (label, last) = if is_name {
        ("Asked: ", signature(ask))
    } else {
        ("Input: ", ask.input.clone())
    };
    let mut last = last.lines();
    lines.extend(last.next().map(|line| (label, line.to_owned())));
    lines.extend(last.map(|line| ("", line.to_owned())));
    lines
}

/// `use a tool`, `use 2 tools`: what the calls of `asks` would do.
pub fn asked(asks: &[Ask]) -> String {
    if !asks.is_empty() && asks.iter().all(Ask::is_access) {
        return ASKS_ACCESS.to_owned();
    }
    if !asks.is_empty() && asks.iter().all(is_new_name) {
        return match asks.len() {
            1 => "add a new name".to_owned(),
            many => format!("add {many} new names"),
        };
    }
    match asks.len() {
        0 | 1 => "use a tool".to_owned(),
        many => format!("use {many} tools"),
    }
}

/// `Allow WebFetch? url`, when that fits in the title of a question.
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
    if is_new_name(ask) {
        return Some(about_name(params, ask));
    }
    if let Some(line) = one_line(ask) {
        params.title = line;
        params.message = format!("Input: {input}");
    }
    Some(params)
}

/// The question about `ask` of `agent` in block `at` of the project's chat.
/// It can also go to the agent's own chat, to read what led to it.
pub fn card_of(agent: &str, ask: &Ask, at: ChatBlockRef) -> Option<UiConfirmParams> {
    let Ask { tool, .. } = ask;
    let mut params = card(ask, at)?;
    let whole = format!("{agent} asks: allow {tool}?");
    params.message = format!("{}\nInput: {}", ask.summary, ask.input);
    if whole.chars().count() > TITLE_LIMIT {
        params.message = format!("Tool: {tool}\n{}", params.message);
    }
    params.title = cut_chars(&whole, TITLE_LIMIT);
    params.choices.push(ConfirmChoice {
        id: OPEN_CHAT.to_owned(),
        label: OPEN_CHAT_LABEL.to_owned(),
        shortcut: Some('o'),
    });
    Some(params)
}

/// The question about a new name, which is a yes or a no.
fn about_name(mut params: UiConfirmParams, ask: &Ask) -> UiConfirmParams {
    let summary = &ask.summary;
    let shown = if let Some(title) = name_question(ask) {
        params.title = title;
        summary.split_once('\n').map_or("", |(_, rest)| rest)
    } else {
        NEW_NAME_TITLE.clone_into(&mut params.title);
        summary
    };
    params.message = format!("{shown}\nAsked: {}", signature(ask));
    // A name gives no permission.
    params.kind = ConfirmKind::Plain;
    for choice in &mut params.choices {
        if choice.id == DENY {
            "No".clone_into(&mut choice.label);
            choice.shortcut = Some('n');
        } else {
            "Yes".clone_into(&mut choice.label);
        }
    }
    params
}

/// The same in the block, before and after the answer.
pub fn words(ask: &Ask) -> String {
    let Ask { tool, summary, .. } = ask;
    if is_new_name(ask) {
        return format!("{summary}\nAsked: {}", signature(ask));
    }
    let first = one_line(ask).unwrap_or_else(|| format!("Allow {tool}?\n{summary}"));
    format!("{first}\nInput: {}", ask.input)
}

#[cfg(test)]
#[path = "team_asks_tests.rs"]
mod tests;
