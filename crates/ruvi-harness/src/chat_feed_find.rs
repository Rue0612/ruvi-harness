//! Finds blocks of a chat by what they show.

use ruvi_plugin_sdk::protocol::ChatBlockKind;

use super::{Feed, Opens};
use crate::chat_marks::Mark;

impl Feed {
    /// The review that waits for the user, by Ruvi's id.
    #[must_use]
    pub fn waiting_review(&self) -> Option<u64> {
        let state = self.lock();
        let mut waiting = state.waiting.iter().rev();
        waiting.find_map(|id| match state.opens.get(id) {
            Some(Opens::Review(review)) => Some(*review),
            _ => None,
        })
    }

    /// Whether a line about `agent`, which this chat opened, waits for the
    /// user.
    #[must_use]
    pub fn waits_for(&self, agent: &str) -> bool {
        let state = self.lock();
        let mut waiting = state.waiting.iter();
        waiting.any(|id| matches!(state.opens.get(id), Some(Opens::Agent(its)) if its == agent))
    }

    /// The line of the last review, when the chat never showed how it ended.
    #[must_use]
    pub fn unfinished_review(&self) -> Option<u64> {
        let state = self.lock();
        let last = state.shown.iter().rev().find(|(_, (kind, _))| {
            matches!(kind, ChatBlockKind::Review | ChatBlockKind::ReviewEnded)
        });
        last.and_then(|(id, (kind, _))| (*kind == ChatBlockKind::Review).then_some(*id))
    }

    /// The blocks that end with `words` and don't wait for the user.
    #[must_use]
    pub fn settled_with(&self, words: &str) -> Vec<(u64, String)> {
        let state = self.lock();
        let shown = state.shown.iter();
        shown
            .filter(|(id, (_, text))| text.ends_with(words) && !state.waiting.contains(id))
            .map(|(id, (_, text))| (*id, text.clone()))
            .collect()
    }

    /// The notices that start with `tag`, and what follows it.
    #[must_use]
    pub fn notices(&self, tag: &str) -> Vec<(u64, String)> {
        let state = self.lock();
        let notices = state.shown.iter().filter_map(|(id, (kind, text))| {
            let rest = text.strip_prefix(tag)?;
            (*kind == ChatBlockKind::Notice).then(|| (*id, rest.to_owned()))
        });
        notices.collect()
    }

    /// The blocks the user marked, in the order given. One the chat no
    /// longer has is left out.
    #[must_use]
    pub fn marked(&self, blocks: &[u64]) -> Vec<Mark> {
        let state = self.lock();
        let is_agent =
            |(_, (kind, _)): &(&u64, &(ChatBlockKind, String))| *kind == ChatBlockKind::Agent;
        let last = state.shown.iter().rev().find(is_agent).map(|(id, _)| *id);
        let mark = |id: &u64| {
            let (kind, text) = state.shown.get(id)?;
            Some(Mark {
                kind: *kind,
                text: text.clone(),
                words: match state.opens.get(id) {
                    Some(Opens::File(words)) => Some(words.clone()),
                    _ => None,
                },
                last: last == Some(*id),
            })
        };
        blocks.iter().filter_map(mark).collect()
    }
}
