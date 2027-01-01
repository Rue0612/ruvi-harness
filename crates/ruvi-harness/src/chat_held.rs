//! What a chat does after a turn that can go on once something outside it
//! changed: a sign-in, the plan of its AI, or a conversation that it lost.

use ruvi_plugin_sdk::tokio::host::Host;

use super::{Chats, Target};
use crate::chat_feed::Feed;
use crate::chat_queue::Message;
use crate::chat_turn::{Held, Reached};

/// What an agent that had started to work is told, in the user's name.
const GO_ON: &str = "Go on where you stopped.";

/// What the user chose for a held turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum After {
    GoOn,
    Stop,
    /// Another AI goes on, once the user chose it.
    Another,
}

/// `sent`, for an agent that already has it.
fn go_on(sent: &Message) -> Message {
    Message {
        text: GO_ON.to_owned(),
        images: Vec::new(),
        marked: 0,
        marks: Vec::new(),
        mode: sent.mode,
        about: sent.about.clone(),
    }
}

impl Chats {
    /// Asks the user about a `held` turn, in the chat `feed` of `target` with
    /// the box `input`. Returns what the agent is sent then: `sent`, or to go
    /// on. Otherwise a message that it did not get goes back to the box.
    pub(super) async fn after_held(
        &self,
        host: &Host,
        place: (&Target, &Feed, u64),
        sent: Message,
        held: Held,
    ) -> Option<Message> {
        let (after, reached) = match held {
            Held::SignedOut(reached) => (self.sign_in_again(host, place, reached).await, reached),
            Held::Lost => (self.ask_to_start_over(host, place).await, Reached::Start),
            Held::PlanIsOut(reached) => (
                Box::pin(self.ask_about_plan(host, place, reached)).await,
                reached,
            ),
        };
        let next = match reached {
            Reached::Start => sent,
            Reached::Midway => go_on(&sent),
        };
        let chats = self.lock();
        // A chat closed meanwhile sends nothing.
        let chat = chats.get(&place.2)?;
        match (after, reached) {
            (After::GoOn, _) => return Some(next),
            (After::Another, _) | (After::Stop, Reached::Start) => chat.outbox.take_back(next),
            (After::Stop, Reached::Midway) => {}
        }
        None
    }
}
