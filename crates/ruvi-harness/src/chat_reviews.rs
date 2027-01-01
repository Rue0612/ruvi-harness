//! What the user does in the reviews of the open chats.

use std::path::Path;

use ruvi_plugin_sdk::protocol::methods;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use super::{Chat, Chats, REVIEW_OVER, tell};
use crate::chat_feed::Feed;
use crate::outcome::Agent;

/// Goes to `review`, or says that it is over.
pub(super) async fn focus(host: &Host, review: u64) {
    let focus = json!({ "review": review });
    let shown = host.request::<_, Value>(methods::REVIEW_FOCUS, &focus);
    if shown.await.is_err() {
        tell(host, REVIEW_OVER).await;
    }
}

impl Chats {
    /// The open chat with the agent in `worktree`.
    pub fn with(&self, worktree: &Path) -> Option<Feed> {
        let chats = self.lock();
        let chat = chats.values().find(|chat| chat.worktree == worktree)?;
        Some(chat.feed.clone())
    }

    /// Takes a `ui/flow/action` of a review's walkthrough.
    pub fn flow_action(&self, host: &Host, params: &Value) {
        if let Some(reviews) = &self.reviews {
            reviews.checks.action(host, params);
            reviews.tests.action(host, params);
        }
    }

    /// Takes a `ui/flow/closed`.
    pub fn flow_closed(&self, params: &Value) {
        if let Some(reviews) = &self.reviews {
            reviews.checks.closed(params);
            reviews.tests.closed(params);
        }
    }

    /// Takes a `review/resolved`. Returns the agent whose work the user
    /// accepted whole.
    pub fn review_resolved(&self, host: &Host, params: Value) -> Option<Agent> {
        if self.notes.resolved(&params) {
            return None;
        }
        if let Some(reviews) = &self.reviews {
            reviews.resolved(host, &params);
        }
        self.outcomes.resolved(params)
    }

    /// Takes a `review/pull-request`.
    pub fn pull_opened(&self, params: &Value) {
        self.outcomes.pull_opened(params);
    }

    /// Opens the notes that `chat`'s agent wrote.
    pub(super) fn open_notes(&self, host: &Host, chat: &Chat) {
        let (notes, host, target) = (self.notes.clone(), host.clone(), chat.target.clone());
        tokio::spawn(async move {
            if let Err(why) = notes.open(&host, &target).await {
                tell(&host, &format!("the notes did not open: {why}")).await;
            }
        });
    }

    /// Says in the chat `input` how many notes of its agent wait.
    pub(super) fn look_at_notes(&self, input: u64) {
        if let Some(chat) = self.lock().get(&input) {
            self.notes.look_aside(&chat.target, &chat.feed);
        }
    }

    /// Takes a `review/undone`.
    pub fn review_undone(&self, host: &Host, params: &Value) {
        if let Some(reviews) = &self.reviews {
            reviews.undone(host, params);
        }
    }
}
