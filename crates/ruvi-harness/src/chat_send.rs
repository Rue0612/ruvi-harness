//! Messages on their way from the box of a chat.

use ruvi_plugin_sdk::protocol::{ChatBlockKind, UiInputSubmitParams};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::Value;

use super::Chats;
use super::subject::Subject;
use crate::chat_feed::Feed;
use crate::chat_output::{self, ChatOut, clean};
use crate::chat_queue::Message;

impl Chats {
    /// `ui/input/submit`: a new turn, after those the chat still waits for.
    pub fn submit(&self, host: &Host, params: Value) {
        let Ok(p) = serde_json::from_value::<UiInputSubmitParams>(params) else {
            return;
        };
        self.send_with(host, p.input.0, (&p.text, p.images), &p.marked, p.subject);
    }

    /// Sends `text` from the box `input`, as a reply to the `marked` blocks.
    pub fn send(&self, host: &Host, input: u64, text: &str, marked: &[u64]) {
        self.send_with(host, input, (text, Vec::new()), marked, None);
    }

    /// [`Self::send`], with the image files that go with the text and the id
    /// of the goal it is `about`.
    fn send_with(
        &self,
        host: &Host,
        input: u64,
        said: (&str, Vec<String>),
        marked: &[u64],
        about: Option<String>,
    ) {
        let (text, images) = (said.0.trim(), said.1);
        let chats = self.lock();
        let Some(chat) = chats.get(&input) else {
            return;
        };
        if text.is_empty() && images.is_empty() {
            return;
        }
        let about = about.map(|id| Subject {
            name: chat.goals.get(&id).unwrap_or(&id).clone(),
            id,
        });
        let message = Message {
            text: text.to_owned(),
            images,
            mode: chat.mode,
            marked: marked.len(),
            marks: chat.feed.marked(marked),
            about,
        };
        if let Some(message) = chat.outbox.take(message, &chat.feed) {
            self.run(host, input, chat, message);
        }
    }
}

/// Shows a message as its turn starts.
pub(super) fn show_sent(feed: &Feed, message: &Message) {
    feed.settle_failed_turns();
    if !message.text.is_empty() {
        feed.show(match &message.about {
            Some(goal) => ChatOut::About {
                goal: goal.name.clone(),
                text: clean(&message.text),
            },
            None => chat_output::user_text(&message.text),
        });
    }
    for path in &message.images {
        feed.show(ChatOut::Block(ChatBlockKind::Image, path.clone()));
    }
}
