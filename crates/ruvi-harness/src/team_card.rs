//! The card that says one agent is enough for a plan (`agent/team`, harness
//! decision `0031`): the user picks one agent or several. The harness counted
//! the numbers on it, and its answers only call a function: no model runs.

use ruvi_harnessd::agent_team::TeamChoice;
use ruvi_plugin_sdk::protocol::{ChatBlockRef, ConfirmChoice, UiConfirmParams};
use serde_json::Value;

use crate::confirm::{AskOutcome, choose_while, wait};
use ruvi_plugin_sdk::tokio::host::Host;

/// The card's title.
const TITLE: &str = "One agent is enough";
/// Put under the card when no answer came.
const NOT_CHOSEN: &str = "not chosen, nothing started";

const fn label(choice: TeamChoice) -> &'static str {
    match choice {
        TeamChoice::OneAgent => "One agent, start now",
        TeamChoice::Team => "Several agents",
    }
}

/// What the card says below its title: the goal, and what several agents would gain.
fn message(ask: &Value) -> String {
    let number = |name: &str| ask.get(name).and_then(Value::as_u64).unwrap_or_default();
    let goal = ask.get("goal").and_then(Value::as_str).unwrap_or_default();
    let (tasks, at_once) = (number("tasks"), number("atOnce"));
    let gain = if at_once <= 1 {
        let tasks = if tasks == 1 {
            "1 task".to_owned()
        } else {
            format!("{tasks} tasks, one after the other")
        };
        format!("{tasks}.\nSeveral agents would not be faster, and would spend more tokens.")
    } else {
        // In tenths, rounded down: never more than the harness counted.
        let tenths = number("speedupPercent") / 10;
        format!(
            "{tasks} tasks, up to {at_once} at once.\nSeveral agents would be at most {}.{} times as \
             fast, and would spend more tokens.",
            tenths / 10,
            tenths % 10
        )
    };
    format!("Goal: {goal}\n{gain}")
}

/// The card in block `at` of the agent's chat.
#[must_use]
pub fn card(ask: &Value, at: ChatBlockRef) -> UiConfirmParams {
    let choice = |choice: TeamChoice| ConfirmChoice {
        id: choice.id().to_owned(),
        label: label(choice).to_owned(),
        shortcut: None,
    };
    UiConfirmParams {
        kind: ruvi_plugin_sdk::protocol::ConfirmKind::default(),
        title: TITLE.to_owned(),
        message: message(ask),
        choices: TeamChoice::ALL.map(choice).to_vec(),
        cancel_id: None,
        default_id: Some(TeamChoice::OneAgent.id().to_owned()),
        approve_id: Some(TeamChoice::OneAgent.id().to_owned()),
        chat: Some(at),
    }
}

/// The card as the chat keeps it.
#[must_use]
pub fn words(ask: &Value) -> String {
    format!("{TITLE}\n{}", message(ask))
}

/// How it ended, put under it.
#[must_use]
pub(crate) fn how(ended: &Result<TeamChoice, AskOutcome>) -> String {
    match ended {
        Ok(choice) => format!("chosen: {}", label(*choice)),
        Err(AskOutcome::Denied) => NOT_CHOSEN.to_owned(),
        Err(why) => format!("{NOT_CHOSEN}: {}", why.status_text()),
    }
}

/// Asks the user in block `at`, for as long as `waits` says that the agent
/// does. Only an explicit choice is one.
pub(crate) fn ask(
    runtime: &tokio::runtime::Handle,
    host: &Host,
    ask: &Value,
    at: ChatBlockRef,
    waits: impl FnMut() -> bool,
) -> Result<TeamChoice, AskOutcome> {
    let picked = choose_while(runtime, host, &card(ask, at), wait(ask), waits)?;
    let mut all = TeamChoice::ALL.into_iter();
    all.find(|choice| picked.choice.as_deref() == Some(choice.id()))
        .ok_or(AskOutcome::Denied)
}

#[cfg(test)]
#[path = "team_card_tests.rs"]
mod tests;
