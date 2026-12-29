//! When the provider's conversation of the project's chat starts again.
//!
//! A model reads the whole conversation again with each request, and from the
//! provider's cache only for a short time. So a long one costs more with each
//! message, and one that rested costs all of itself again.

use crate::chats::{Chat, Talk};
use crate::day_spend::Amount;
use crate::models::ModelChoice;

/// After this many seconds without a message, no provider still has the
/// conversation in its cache.
pub(crate) const PAUSE_SECS: u64 = 60 * 60;
/// A conversation of this many tokens is big.
const BIG_TOKENS: u64 = 60_000;
/// So is one of this many answers, for an agent that says no tokens.
const MANY_ANSWERS: u32 = 40;

impl Talk {
    /// The conversation after one more answer, which `spent` that and made
    /// `calls` tool calls. The model read the conversation once for each call
    /// and once more, so this is about its size in the middle of the answer.
    pub(crate) fn after(self, spent: Amount, calls: usize) -> Self {
        let requests = u64::try_from(calls).unwrap_or(u64::MAX).saturating_add(1);
        let read = spent.tokens.saturating_add(spent.cached_tokens);
        Self {
            answers: self.answers.saturating_add(1),
            tokens: read / requests,
        }
    }

    const fn is_big(self) -> bool {
        self.tokens >= BIG_TOKENS || self.answers >= MANY_ANSWERS
    }
}

/// Whether the message that comes `now` starts a new conversation with
/// `choice`: there is none, it rested, it is big, or it was with another
/// agent.
pub(crate) fn starts_again(chat: &Chat, choice: &ModelChoice, now: u64) -> bool {
    !chat.has_session() || rested(chat, now) || chat.talk.is_big() || chat.backend != choice.agent
}

/// Whether the user made a pause since the last message.
pub(crate) const fn rested(chat: &Chat, now: u64) -> bool {
    now.saturating_sub(chat.last_used) >= PAUSE_SECS
}

/// Forgets the provider's conversation, so the next message starts a new one.
pub(crate) fn start_again(chat: &mut Chat) {
    chat.memory += 1;
    chat.unread = true;
    chat.talk = Talk::default();
}

#[cfg(test)]
#[path = "renew_tests.rs"]
mod tests;
