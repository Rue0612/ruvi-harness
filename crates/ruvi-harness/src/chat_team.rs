//! What a chat does after the user chose one agent for the plan of a Plan
//! turn (harness decision `0031`).

use std::path::Path;

use super::ai::show_status;
use super::{Chats, Target};
use crate::chat_queue::Message;
use crate::mode::Mode;
use ruvi_plugin_sdk::tokio::host::Host;

/// What the agent is told, in the user's name: they picked it on the card.
const DO_IT_ALONE: &str = "One agent. Do the work of your plan yourself.";

impl Chats {
    /// The Plan turn only read, so the chat `input` goes to Build and the
    /// work starts with the returned message. `None` once the chat is closed,
    /// and in the project's chat, whose AI opens that agent itself.
    pub(super) fn work_alone(&self, host: &Host, input: u64) -> Option<Message> {
        let mut chats = self.lock();
        let chat = chats.get_mut(&input)?;
        if chat.target.is_project() {
            return None;
        }
        chat.mode = Mode::Build;
        show_status(host, input, &chat.target, chat.mode, chat.ai.as_ref());
        Some(Message {
            text: DO_IT_ALONE.to_owned(),
            images: Vec::new(),
            mode: chat.mode,
            marked: 0,
            marks: Vec::new(),
            about: None,
        })
    }
}

impl Chats {
    /// The open chat with `target`, by its box.
    pub(super) fn input_of(&self, target: &Target) -> Option<u64> {
        let real = |root: &Path| root.canonicalize().unwrap_or_else(|_| root.to_owned());
        let root = real(&target.project_root);
        let chats = self.lock();
        let mut chats = chats.iter();
        let is_its = |chat: &Target| chat.id == target.id && real(&chat.project_root) == root;
        chats
            .find(|(_, chat)| is_its(&chat.target))
            .map(|(input, _)| *input)
    }

    /// Whether the chat with `target` is open.
    pub fn has(&self, target: &Target) -> bool {
        self.input_of(target).is_some()
    }

    /// Sends `text` to `target` in its open chat, as if the user wrote it
    /// there. `mode` changes the chat's. `false` when the chat is not open.
    pub fn say(&self, host: &Host, target: &Target, text: String, mode: Option<Mode>) -> bool {
        let Some(input) = self.input_of(target) else {
            return false;
        };
        let mut chats = self.lock();
        let Some(chat) = chats.get_mut(&input) else {
            return false;
        };
        if let Some(mode) = mode {
            chat.mode = mode;
            show_status(host, input, &chat.target, mode, chat.ai.as_ref());
        }
        let message = Message {
            text,
            images: Vec::new(),
            mode: chat.mode,
            marked: 0,
            marks: Vec::new(),
            about: None,
        };
        if let Some(message) = chat.outbox.take(message, &chat.feed) {
            self.run(host, input, chat, message);
        }
        true
    }
}

#[cfg(test)]
#[path = "chat_team_tests.rs"]
mod tests;
