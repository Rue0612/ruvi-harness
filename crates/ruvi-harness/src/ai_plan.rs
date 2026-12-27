//! The plan of an AI that ran out, as the daemon's `agent/list` tells it, and
//! what the user is asked about it (harness decision `0075`). The chats and
//! the pending list ask the same.

use ruvi_harnessd::plan_limits::Answer;
use ruvi_plugin_sdk::protocol::ConfirmChoice;
use serde::Deserialize;

use crate::chat_output::clean;

/// Choice ids. Those of an [`Answer`] are the daemon's names.
const WAIT: &str = "wait";
const NOW: &str = "now";
const EXTRA: &str = "extra";
const STOP: &str = "stop";
/// Use another AI, in the chat that asks.
pub const ANOTHER: &str = "another";

/// A plan that ran out.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiPlan {
    /// The agent of the config that uses it.
    pub agent: String,
    /// What its driver calls the AI.
    name: String,
    /// When it renews, such as `at 15:24`, if that is known.
    renews: Option<String>,
    /// That time is over.
    renewed: bool,
    /// What the provider said.
    reason: String,
    /// The account can go on now for money.
    extra_usage: bool,
    /// What the user chose, once they did.
    pub answer: Option<Answer>,
    /// The goals whose teams stopped for it.
    pub goals: Vec<String>,
}

/// The daemon's answer that the choice `id` stands for.
pub fn answer_of(id: &str) -> Option<Answer> {
    match id {
        WAIT => Some(Answer::Wait),
        NOW => Some(Answer::Now),
        EXTRA => Some(Answer::Extra),
        STOP => Some(Answer::Stop),
        _ => None,
    }
}

fn choice(id: &str, label: &str) -> ConfirmChoice {
    ConfirmChoice {
        id: id.to_owned(),
        label: label.to_owned(),
        shortcut: None,
    }
}

impl AiPlan {
    /// Not every AI has a plan that renews, so only one that told when it does
    /// is called a plan.
    pub fn title(&self) -> String {
        let name = clean(&self.name);
        if self.renews.is_some() {
            format!("Your {name} plan ran out")
        } else {
            format!("{name} has no usage left")
        }
    }

    /// Whom an answer is for.
    pub fn shared(&self) -> String {
        let name = clean(&self.name);
        format!("Your answer counts for every agent that uses {name}.")
    }

    /// When it renews, while that is still to come.
    fn renews(&self) -> Option<&str> {
        self.renews.as_deref().filter(|_| !self.renewed)
    }

    /// What is known about when it works again.
    pub fn when(&self) -> String {
        match self.renews() {
            Some(renews) => format!("It renews {}.", clean(renews)),
            None if self.renewed => "It should have renewed by now.".to_owned(),
            None => format!(
                "Nobody knows when it works again. The provider said: {}",
                clean(&self.reason)
            ),
        }
    }

    /// Whether agents wait for it to renew.
    pub fn is_awaited(&self) -> bool {
        self.answer == Some(Answer::Wait)
    }

    /// What the user can choose now, the best one that costs nothing first.
    /// `another` offers another AI.
    pub fn choices(&self, another: bool) -> Vec<ConfirmChoice> {
        let mut choices = Vec::new();
        match (self.is_awaited(), self.renews()) {
            (false, Some(renews)) => {
                let label = format!("Wait, and go on {}", clean(renews));
                choices.push(choice(WAIT, &label));
            }
            // Going on now would cost money, which is the next choice.
            (true, Some(_)) if self.extra_usage => {}
            (true, Some(_)) => choices.push(choice(NOW, "Try again now")),
            (_, None) => choices.push(choice(NOW, "Go on now")),
        }
        if self.extra_usage {
            choices.push(choice(EXTRA, "Go on now with paid extra usage"));
        }
        if another {
            choices.push(choice(ANOTHER, "Choose another AI"));
        }
        let stop = if self.is_awaited() {
            "Stop waiting"
        } else {
            "Stop here"
        };
        choices.push(choice(STOP, stop));
        choices
    }
}

#[cfg(test)]
#[path = "ai_plan_tests.rs"]
mod tests;
