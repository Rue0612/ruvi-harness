//! The reviews that wait in saved chats with no tab (harness decision
//! `0125`). A review lives in Ruvi, so closing Ruvi loses it: the daemon says
//! which chats have work that the user has not reviewed, and opening one
//! opens the review again.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_plugin_sdk::protocol::UiPendingItem;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::agents_map_cards::OnMap;
use crate::chat::one_line;
use crate::daemon::DaemonClient;
use crate::home_facts::Place;
use crate::news::News;
use crate::other_ruvis_said::Kind;

/// Starts the id of the item, which no goal, plan or request has.
const ID: &str = "review of ";
/// What the item says of a chat with no title.
const NO_TITLE: &str = "work to review";

/// A saved chat with work to review.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ToReview {
    pub id: String,
    title: Option<String>,
}

impl ToReview {
    /// Its line in the pending list.
    pub fn item(&self) -> UiPendingItem {
        UiPendingItem {
            id: one_line(&format!("{ID}{}", self.id)),
            kind: Kind::Review.name().to_owned(),
            text: one_line(self.title.as_deref().unwrap_or(NO_TITLE)),
            place: one_line(&self.id),
        }
    }
}

/// What can change which reviews wait: the daemon is asked again only when
/// this is another one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Seen {
    /// The daemon answers.
    up: bool,
    /// The agents that run without a tab, and whether a turn does.
    agents: BTreeSet<(String, bool)>,
    /// The chats with a tab.
    open: HashSet<String>,
    /// How many chats were deleted.
    deleted: u64,
}

/// The reviews that wait, as the daemon said last.
#[derive(Clone, Default)]
pub struct ReviewWaits {
    all: Arc<Mutex<Vec<ToReview>>>,
    seen: Arc<watch::Sender<Seen>>,
}

impl ReviewWaits {
    fn lock(&self) -> MutexGuard<'_, Vec<ToReview>> {
        // A panic while holding the lock leaves the list usable.
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Those that wait, the chat used last first.
    pub fn list(&self) -> Vec<ToReview> {
        self.lock().clone()
    }

    /// The one that the pending list calls `item`, while it waits.
    pub fn find(&self, item: &str) -> Option<ToReview> {
        let all = self.lock();
        all.iter().find(|one| one.item().id == item).cloned()
    }

    /// The daemon said which `agents` run in this project, or is not there
    /// when `None`, and the chats of `open` have a tab, which shows its own
    /// review.
    pub fn saw<'a>(&self, agents: Option<impl Iterator<Item = &'a OnMap>>, open: HashSet<String>) {
        self.lock().retain(|one| !open.contains(&one.id));
        self.seen.send_if_modified(|seen| {
            let up = agents.is_some();
            let agents = agents.into_iter().flatten();
            let agents = agents.filter(|agent| !open.contains(&agent.id));
            let now = Seen {
                up,
                agents: agents.map(|a| (a.id.clone(), a.is_idle())).collect(),
                open,
                deleted: seen.deleted,
            };
            let changed = *seen != now;
            *seen = now;
            changed
        });
    }

    /// The chat `id` was deleted.
    pub fn deleted(&self, id: &str) {
        self.lock().retain(|one| one.id != id);
        self.seen.send_modify(|seen| seen.deleted += 1);
    }

    /// Asks the daemon after each change, one call at a time, and tells
    /// `news` when the answer is another one. Until Ruvi closes.
    pub async fn follow(self, place: Place, news: News) {
        let Some(root) = place.root.clone() else {
            return std::future::pending().await;
        };
        let mut seen = self.seen.subscribe();
        seen.mark_changed();
        while seen.changed().await.is_ok() {
            if !seen.borrow_and_update().up {
                continue;
            }
            let (client, root) = (DaemonClient::new(&place.socket), root.clone());
            let asked = tokio::task::spawn_blocking(move || ask(&client, &root)).await;
            // An older daemon has no such method.
            let Ok(Some(now)) = asked else {
                continue;
            };
            let before = std::mem::replace(&mut *self.lock(), now.clone());
            if before != now {
                news.tell();
            }
        }
        // `self` has the sender, so the loop has no end.
    }
}

/// Blocks on the daemon.
fn ask(client: &DaemonClient, root: &Path) -> Option<Vec<ToReview>> {
    let answer = client.call("chat/waiting", &json!({ "repoPath": root }));
    let mut answer: Value = answer.ok()?;
    serde_json::from_value(answer["chats"].take()).ok()
}

#[cfg(test)]
#[path = "review_waits_tests.rs"]
mod tests;
