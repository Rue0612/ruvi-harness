//! The review of work from before that the user has not finished: a review
//! lives in Ruvi, so closing Ruvi loses it, while the daemon still knows how
//! far the user got (`review_heads` module).

use std::path::Path;

use ruvi_harnessd::client::DaemonClient;
use serde_json::{Value, json};

use super::{Chats, Target};
use crate::chat_output::{self, TurnEnd};
use crate::review::{self, REVIEW_POLICY, Reviews};
use ruvi_plugin_sdk::tokio::host::Host;

/// Whether a review may open: the daemon reviews turns, and no turn of the
/// agent runs, whose end opens one. Blocks on the daemon.
fn is_idle(target: &Target, worktree: &Path) -> bool {
    let client = DaemonClient::new(&target.socket);
    let call = |method| client.call(method, &json!({})).unwrap_or(Value::Null);
    if call("daemon/status")["writePolicy"] != REVIEW_POLICY {
        return false;
    }
    let listed = call("agent/list");
    let mut agents = listed["agents"].as_array().into_iter().flatten();
    // The same id in another repository is another agent.
    agents.any(|agent| {
        agent["id"] == *target.id
            && agent["worktree"].as_str().map(Path::new) == Some(worktree)
            && agent["state"] == "idle"
    })
}

impl Chats {
    /// Opens the review of what the agent of the chat `input` did and the
    /// user has not reviewed, if anything. Messages wait until it is open.
    ///
    /// Nothing to do when this Ruvi made a review of the agent already: it
    /// still has it, or the user is done with it.
    pub(super) fn review_unfinished(&self, host: &Host, input: u64) {
        let Some(reviews) = self.reviews.clone() else {
            return;
        };
        let chats = self.lock();
        let Some(chat) = chats.get(&input) else {
            return;
        };
        if reviews.since(&chat.target).is_some() {
            return;
        }
        chat.outbox.hold();
        let (host, this) = (host.clone(), self.clone());
        tokio::spawn(async move {
            this.open_unfinished(&host, input, &reviews).await;
            let chats = this.lock();
            let Some(chat) = chats.get(&input) else {
                return;
            };
            let next = chat
                .outbox
                .next(TurnEnd::Finished, &host, input, &chat.feed);
            if let Some(message) = next {
                this.run(&host, input, chat, message);
            }
        });
    }

    async fn open_unfinished(&self, host: &Host, input: u64, reviews: &Reviews) {
        let Some((target, worktree, feed)) = self.lock().get(&input).map(|chat| {
            (
                chat.target.clone(),
                chat.worktree.clone(),
                chat.feed.clone(),
            )
        }) else {
            return;
        };
        let asked = target.clone();
        let idle = tokio::task::spawn_blocking(move || is_idle(&asked, &worktree)).await;
        if !idle.unwrap_or(false) {
            return;
        }
        let opened = |review, note| {
            self.outcomes.opened_again(review, &target, &feed, note);
        };
        let note = match review::after_turn(host, &target, reviews, opened).await {
            Ok(note) => note,
            Err(err) => Some(format!("the unfinished review did not open: {err}")),
        };
        if let Some(note) = note {
            feed.show(chat_output::note("review", &note));
        }
    }
}

#[cfg(test)]
#[path = "chat_unfinished_tests.rs"]
mod tests;
