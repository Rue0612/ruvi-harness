//! The agents that the project's chat opened, in that chat (harness decision
//! `0117`).

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::json;

use super::asks::Waiting;
use super::{Chat, Chats, Start, Target, reviews};
use crate::chat_opened::{OpenedAgent, is_plan};
use crate::outcome::Agent;
use crate::team_list::{Ask, Goal};

/// Takes the answer to a call of an agent that the project's chat opened.
pub const AGENT_ALLOW: &str = "agent/allow";
/// Longest a chat that opens takes to ask what waits.
const ASKS_SOON: Duration = Duration::from_secs(2);

/// A plan that has a line in the project's chat (decision `0139`).
pub enum PlanLine {
    Of(Box<Goal>),
    /// It is not on the map any more.
    Gone,
}

impl Chats {
    /// Whether the project's chat opened the agent of `target`.
    pub(super) fn is_opened(&self, target: &Target) -> bool {
        self.opened.of(&target.project_root).has(&target.id)
    }

    /// Goes to the chat of `agent`, which `chat` opened. Work that waits for
    /// a review opens it there.
    pub(super) fn open_opened(&self, host: &Host, chat: &Chat, agent: &str) {
        let target = chat.target.agent(agent);
        let start = Start {
            keys: chat.keys.clone(),
            ..Start::default()
        };
        let (host, chats) = (host.clone(), self.clone());
        let known = self.opened.of(&target.project_root);
        let has_review = known.has_review(&target.id);
        let waits = known.is_waiting(&target.id);
        let asks = known.asks_first(&target.id).map(|ask| ask.hash);
        tokio::spawn(async move {
            if waits {
                return chats.go_to_opened(&host, &target, asks.as_deref()).await;
            }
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

    /// Says in the chats of projects how the agents they opened are doing,
    /// and asks there, and in the chats of these agents, for a yes to what
    /// they want to do. A turn that runs has the end of its chat, so what
    /// comes there waits for it.
    pub fn show_opened(&self, host: &Host) {
        let mut chats = self.lock();
        let open: HashSet<Agent> = chats
            .values()
            .map(|chat| (chat.target.project_root.clone(), chat.target.id.clone()))
            .collect();
        for (input, chat) in chats.iter_mut() {
            let target = chat.target.clone();
            let root = &target.project_root;
            let known = self.opened.of(root);
            let is_free = !chat.outbox.is_running();
            if target.is_project() {
                // An open chat has the review itself.
                let waits = |id: &str| {
                    known.has_review(id) && !open.contains(&(root.clone(), id.to_owned()))
                };
                chat.feed.show_agents(is_free, waits);
                let all = known.agents();
                let all = all.iter().flat_map(|agent| waiting(&target, agent, true));
                self.ask_each(host, chat, all.collect(), is_free);
                if is_free && known.is_woken() {
                    self.look_for_turn(host, *input, chat);
                }
            } else if let Some(agent) = known.agents().iter().find(|agent| agent.id == target.id) {
                self.ask_each(host, chat, waiting(&target, agent, false), true);
                if is_free && known.is_working(&target.id) {
                    self.look_for_turn(host, *input, chat);
                }
            }
        }
    }

    /// Shows the turn of an open chat's agent that this Ruvi didn't start, if
    /// there is one: it goes on by itself once the user answered it.
    fn look_for_turn(&self, host: &Host, input: u64, chat: &mut Chat) {
        if std::mem::replace(&mut chat.team.looks, true) {
            return;
        }
        let (host, chats, target) = (host.clone(), self.clone(), chat.target.clone());
        tokio::spawn(async move {
            let missed = chats.missed(&target).await;
            let is_free = chats.lock().get_mut(&input).is_some_and(|chat| {
                chat.team.looks = false;
                !chat.outbox.is_running()
            });
            if let Some(missed) = missed.filter(|_| is_free) {
                chats.follow(&host, input, missed);
            }
        });
    }

    /// Goes from the project's chat to that of `agent`, which waits for the
    /// user, without starting it: on what it asks `about`, if that is named.
    pub(super) async fn go_to_opened(&self, host: &Host, agent: &Target, about: Option<&str>) {
        let keys = {
            let chats = self.lock();
            let mut chats = chats.values();
            chats
                .find(|chat| chat.target.is_project())
                .map(|chat| chat.keys.clone())
        };
        let start = Start {
            keys: keys.unwrap_or_default(),
            ..Start::default()
        };
        let mut heard = self.news.listen();
        if !crate::plugin::open_asleep(host, self, agent, start).await {
            return;
        }
        let about = about.unwrap_or_default();
        // The chat asks once it is told that it is open.
        let asks = async {
            while !about.is_empty()
                && matches!(self.asking(agent, about), Some((_, None)))
                && heard.changed().await.is_ok()
            {}
        };
        let _ = tokio::time::timeout(ASKS_SOON, asks).await;
        crate::plugin::go_to_asking(host, self, agent, about).await;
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

    /// What the block `at` of the chat in `tab` says of a plan. `None` when it
    /// is no line of one.
    pub fn plan_at(&self, tab: u64, at: u64) -> Option<PlanLine> {
        let (root, id) = self.agent_at(tab, at).filter(|(_, id)| is_plan(id))?;
        let goal = self.opened.of(&root).plan(&id);
        Some(goal.map_or(PlanLine::Gone, |goal| PlanLine::Of(Box::new(goal))))
    }
}

/// The calls of `agent` that wait, for its own chat `target` or for the
/// project's.
fn waiting(target: &Target, agent: &OpenedAgent, in_project: bool) -> Vec<Waiting> {
    let its = target.agent(&agent.id);
    let one = |ask: &Ask| Waiting {
        ask: ask.clone(),
        answer: (
            AGENT_ALLOW,
            json!({ "repoPath": its.project_root, "id": its.id }),
        ),
        of: in_project.then(|| its.clone()),
    };
    agent.asks.iter().map(one).collect()
}

#[cfg(test)]
#[path = "chat_open_agents_tests.rs"]
mod tests;
