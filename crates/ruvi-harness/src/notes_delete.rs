//! Deleting notes from their window, always after a question (decision
//! `0154`): one, those of one chat, or those of every agent.

use ruvi_harnessd::agent_confirm::DIALOG_MESSAGE_LIMIT;
use ruvi_harnessd::agent_memory_kept::KeptNote;
use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::hidden_chars::show_hidden;
use ruvi_harnessd::project_chat::PROJECT_CHAT;
use ruvi_plugin_sdk::protocol::{
    ConfirmChoice, ConfirmKind, UiConfirmParams, UiConfirmResult, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;

const KEEP: &str = "keep";
const ONE: &str = "delete";
const OF_CHAT: &str = "chat";
const OF_AGENTS: &str = "agents";
/// What the harness wrote from a test run is no agent's word.
const AFTER_ALL: &str = "No agent gets them any more. The notes of the harness itself stay.";

/// What a yes deletes: exactly the notes that the question was about, so none
/// that came later.
struct Choice {
    id: &'static str,
    label: String,
    notes: Vec<String>,
}

/// A question, and what each answer deletes.
pub(crate) struct Question {
    title: &'static str,
    message: String,
    keep: &'static str,
    choices: Vec<Choice>,
}

fn ids(notes: &[&KeptNote]) -> Vec<String> {
    notes.iter().map(|note| note.note.id.clone()).collect()
}

fn count(notes: usize) -> String {
    format!("{notes} {}", if notes == 1 { "note" } else { "notes" })
}

impl Question {
    /// About `note` alone.
    pub(crate) fn one(note: &KeptNote) -> Self {
        let title = show_hidden(&note.note.title);
        Self {
            title: "Delete this note?",
            message: format!("{title}\n\nNo agent gets it any more."),
            keep: "Keep it",
            choices: vec![Choice {
                id: ONE,
                label: "Delete".to_owned(),
                notes: ids(&[note]),
            }],
        }
    }

    /// About those of `all` from the chat of `note`, and those of every
    /// agent. `None` when no agent wrote any.
    pub(crate) fn several(note: &KeptNote, all: &[KeptNote]) -> Option<Self> {
        let of_agents: Vec<&KeptNote> = all.iter().filter(|note| note.chat.is_some()).collect();
        let same = |other: &&&KeptNote| other.chat == note.chat;
        let of_chat: Vec<&KeptNote> = of_agents.iter().filter(same).copied().collect();
        let mut message = String::new();
        let mut choices = Vec::new();
        if let Some(agent) = note.agent.as_deref().filter(|_| !of_chat.is_empty()) {
            let from = if agent == PROJECT_CHAT {
                "the project's chat".to_owned()
            } else {
                format!("the same chat of {}", show_hidden(agent))
            };
            let titles = of_chat.iter().map(|note| show_hidden(&note.note.title));
            let titles: Vec<String> = titles.map(|title| format!("- {title}")).collect();
            message = format!("From {from}:\n{}", titles.join("\n"));
            choices.push(Choice {
                id: OF_CHAT,
                label: format!("Delete {} of this chat", count(of_chat.len())),
                notes: ids(&of_chat),
            });
        }
        if of_agents.len() > of_chat.len() {
            choices.push(Choice {
                id: OF_AGENTS,
                label: format!("Delete {} of all agents", count(of_agents.len())),
                notes: ids(&of_agents),
            });
        }
        // What the yes does is never what gets cut off.
        let room = DIALOG_MESSAGE_LIMIT.saturating_sub(AFTER_ALL.chars().count() + 2);
        let message = cut_chars(&message, room);
        (!choices.is_empty()).then(|| Self {
            title: "Delete several notes?",
            message: format!("{message}\n\n{AFTER_ALL}").trim_start().to_owned(),
            keep: "Keep them",
            choices,
        })
    }

    /// The dialog. No key says yes at once, and closing it keeps the notes.
    fn dialog(&self) -> UiConfirmParams {
        let choice = |id: &str, label: &str, shortcut| ConfirmChoice {
            id: id.to_owned(),
            label: label.to_owned(),
            shortcut,
        };
        let yes = self.choices.iter();
        let yes = yes.map(|yes| choice(yes.id, &yes.label, None));
        UiConfirmParams {
            title: self.title.to_owned(),
            message: cut_chars(&self.message, DIALOG_MESSAGE_LIMIT),
            choices: [choice(KEEP, self.keep, Some('k'))]
                .into_iter()
                .chain(yes)
                .collect(),
            kind: ConfirmKind::Danger,
            cancel_id: Some(KEEP.to_owned()),
            default_id: Some(KEEP.to_owned()),
            approve_id: None,
            chat: None,
        }
    }

    /// Asks, and returns the notes to delete: none without a yes.
    pub(crate) async fn ask(self, host: &Host) -> Vec<String> {
        let answer = host
            .request::<_, UiConfirmResult>(methods::UI_CONFIRM, &self.dialog())
            .await;
        let chosen = answer.ok().and_then(|answer| answer.choice);
        let mut choices = self.choices.into_iter();
        let yes = choices.find(|choice| chosen.as_deref() == Some(choice.id));
        yes.map(|yes| yes.notes).unwrap_or_default()
    }
}

#[cfg(test)]
#[path = "notes_delete_tests.rs"]
mod tests;
