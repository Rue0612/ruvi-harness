//! The review of work from before that the user has not finished: a review
//! lives in Ruvi, so closing Ruvi loses it, while the daemon still knows how
//! far the user got (`review_heads` module).

use std::path::Path;

use crate::daemon::DaemonClient;
use serde_json::{Value, json};

use super::{Chats, Target};
use crate::chat_output::{self, TurnEnd};
use crate::review::{self, REVIEW_POLICY, Reviews};
use ruvi_plugin_sdk::tokio::host::Host;

/// Whether a review may open: the daemon reviews turns, the agent's branch is
/// there, and no turn of the agent runs, whose end opens one. A resting agent has none, and is not
/// started for it. Blocks on the daemon.
fn no_turn_runs(target: &Target, worktree: &Path) -> bool {
    let client = DaemonClient::new(&target.socket);
    let call = |method| client.call(method, &json!({})).unwrap_or(Value::Null);
    if call("daemon/status")["writePolicy"] != REVIEW_POLICY {
        return false;
    }
    let its = json!({ "repoPath": target.project_root, "id": target.id });
    if client.call("worktree/get", &its).is_err() {
        return false;
    }
    // Without the list, a turn may be running.
    let listed = call("agent/list");
    let Some(agents) = listed["agents"].as_array() else {
        return false;
    };
    // The same id in another repository is another agent.
    !agents.iter().any(|agent| {
        agent["id"] == *target.id
            && agent["worktree"].as_str().map(Path::new) == Some(worktree)
            && agent["state"] != "idle"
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
            this.open_unfinished(&host, input, &reviews, true).await;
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

    /// Opens that review. The agent explains its work, unless it is `old`.
    pub(super) async fn open_unfinished(
        &self,
        host: &Host,
        input: u64,
        reviews: &Reviews,
        old: bool,
    ) {
        let Some((target, worktree, feed)) = self.lock().get(&input).map(|chat| {
            (
                chat.target.clone(),
                chat.worktree.clone(),
                chat.feed.clone(),
            )
        }) else {
            return;
        };
        if target.is_project() {
            return;
        }
        let asked = target.clone();
        let free = tokio::task::spawn_blocking(move || no_turn_runs(&asked, &worktree)).await;
        if !free.unwrap_or(false) {
            return;
        }
        let opened = |review, note| {
            self.outcomes.opened_again(review, &target, &feed, note);
        };
        let note = match review::after_turn(host, &target, reviews, opened, old).await {
            Ok(note) => note,
            Err(err) => Some(format!("the unfinished review did not open: {err}")),
        };
        if let Some(note) = note {
            feed.show(chat_output::note("review", &note));
        }
        // The turn that ended may have written some.
        self.notes.look_aside(&target, &feed);
    }
}

#[cfg(test)]
#[path = "chat_unfinished_tests.rs"]
mod tests;
