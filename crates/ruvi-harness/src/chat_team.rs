//! What a chat does after the user chose one agent for the plan of a Plan
//! turn (harness decision `0031`).

use super::Chats;
use super::ai::show_status;
use crate::chat_queue::Message;
use crate::host::Host;
use crate::mode::Mode;

/// What the agent is told, in the user's name: they picked it on the card.
const DO_IT_ALONE: &str = "One agent. Do the work of your plan yourself.";

impl Chats {
    /// The Plan turn only read, so the chat `input` goes to Build and the
    /// work starts with the returned message. `None` once the chat is closed.
    pub(super) fn work_alone(&self, host: &Host, input: u64) -> Option<Message> {
        let mut chats = self.lock();
        let chat = chats.get_mut(&input)?;
        chat.mode = Mode::Build;
        show_status(host, input, chat.mode, chat.ai.as_ref());
        Some(Message {
            text: DO_IT_ALONE.to_owned(),
            mode: chat.mode,
            marked: 0,
            marks: Vec::new(),
        })
    }
}

#[cfg(test)]
#[path = "chat_team_tests.rs"]
mod tests;
