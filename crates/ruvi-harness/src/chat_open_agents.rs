//! The agents that the project's chat opened, in that chat (harness decision
//! `0117`).

use std::collections::HashSet;
use std::path::Path;

use ruvi_plugin_sdk::tokio::host::Host;

use super::{Chat, Chats, Start, Target, reviews};
use crate::outcome::Agent;

impl Chats {
    /// Whether the project's chat opened the agent of `target`.
    pub(super) fn is_opened(&self, target: &Target) -> bool {
        self.opened.of(&target.project_root).has(&target.id)
    }

    /// Goes to the chat of `agent`, which `chat` opened. Work that waits for
    /// a review opens it there.
    pub(super) fn open_opened(&self, host: &Host, chat: &Chat, agent: String) {
        let target = Target {
            id: agent,
            ..chat.target.clone()
        };
        let start = Start {
            keys: chat.keys.clone(),
            ..Start::default()
        };
        let has_review = self.opened.of(&target.project_root).has_review(&target.id);
        let (host, chats) = (host.clone(), self.clone());
        tokio::spawn(async move {
            let open = crate::plugin::open_chat(host.clone(), chats.clone(), target.clone(), start);
            open.await;
            if has_review && let Some(review) = chats.review_of(&target).await {
                reviews::focus(&host, review).await;
            }
        });
    }

    /// The review that waits in the open chat of `target`, once the chat did
    /// all that it does when it opens.
    async fn review_of(&self, target: &Target) -> Option<u64> {
        let mut heard = self.news.listen();
        loop {
            {
                let chats = self.lock();
                let chat = chats.values().find(|chat| chat.target == *target)?;
                let review = chat.feed.waiting_review();
                if review.is_some() || !chat.outbox.is_running() {
                    return review;
                }
            }
            heard.changed().await.ok()?;
        }
    }

    /// Says in the chats of projects how the agents they opened are doing.
    /// A turn that runs has the end of its chat, so what ended waits for it.
    pub fn show_opened(&self) {
        let chats = self.lock();
        let open: HashSet<Agent> = chats
            .values()
            .map(|chat| (chat.target.project_root.clone(), chat.target.id.clone()))
            .collect();
        for chat in chats.values().filter(|chat| chat.target.is_project()) {
            let root = &chat.target.project_root;
            let known = self.opened.of(root);
            // An open chat has the review itself.
            let waits =
                |id: &str| known.has_review(id) && !open.contains(&(root.clone(), id.to_owned()));
            chat.feed.show_agents(!chat.outbox.is_running(), waits);
        }
    }

    /// Whether the open chat of the project at `root` lists the work of the
    /// agent `id`, which waits for a review.
    pub fn has_line_of(&self, root: &Path, id: &str) -> bool {
        let chats = self.lock();
        let is_its = |chat: &&Chat| {
            let project = &chat.target.project_root;
            chat.target.is_project()
                && (project == root || project.canonicalize().is_ok_and(|its| its == root))
        };
        let mut projects = chats.values().filter(is_its);
        projects.any(|chat| chat.feed.waits_for(id))
    }

    /// The agent whose line the block `at` of the chat in `tab` is.
    pub fn agent_at(&self, tab: u64, at: u64) -> Option<Agent> {
        let chats = self.lock();
        let chat = chats.values().find(|chat| chat.feed.tab() == tab)?;
        Some((chat.target.project_root.clone(), chat.feed.agent_of(at)?))
    }
}

#[cfg(test)]
#[path = "chat_open_agents_tests.rs"]
mod tests;
