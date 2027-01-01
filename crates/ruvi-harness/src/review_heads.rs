//! How far each agent's work was reviewed, so the next review holds only
//! later work.
//!
//! This Ruvi starts it at the last head it proposed. The daemon keeps, for
//! the next Ruvi, only what the user is done with: a review still open when
//! Ruvi closes is lost, so its work has to be proposed again.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::daemon::DaemonClient;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::chat::Target;
use crate::outcome::Outcomes;
use crate::review::{Review, Work};
use crate::review_accepted::Accepted;
use crate::review_again::Tests;
use crate::review_checks::Checks;
use crate::review_proofs::OpenedReview;
use crate::review_pull_text::Pull;
use crate::review_sent::{Sent, went_to_pull_request};
use crate::review_share::Shared;

/// An agent: its project and id.
pub(crate) type Agent = (PathBuf, String);

/// One agent's reviews.
struct Progress {
    target: Target,
    /// The head of the last review this Ruvi made.
    head: String,
    /// The base of each review that waits for the user. Ruvi numbers them in
    /// order, so the first is the oldest.
    open: BTreeMap<u64, String>,
}

impl Progress {
    /// The commit up to which the user is done.
    fn done(&self) -> &str {
        self.open.values().next().unwrap_or(&self.head)
    }
}

/// The reviews of every agent.
#[derive(Clone, Default)]
pub struct Reviews {
    agents: Arc<Mutex<HashMap<Agent, Progress>>>,
    /// One save at a time, so an older one never lands last.
    saving: Arc<Mutex<()>>,
    /// The open walkthroughs, and what their keys found.
    pub(crate) checks: Checks,
    /// The buffers with accepted code that is not saved.
    pub(crate) accepted: Accepted,
    /// Where the chats show their reviews.
    pub(crate) outcomes: Outcomes,
    /// The open reviews, joined and tested again when the accepted line moves.
    pub(crate) tests: Tests,
    /// The accepted code the running agents got.
    shared: Shared,
    /// The accepted code that is in pull requests and not in the user's files.
    pub(crate) sent: Sent,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while holding the lock leaves the state usable.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn agent_of(target: &Target) -> Agent {
    (target.project_root.clone(), target.id.clone())
}

impl Reviews {
    /// The reviews of the chats that show them in `outcomes`.
    pub(crate) fn new(outcomes: Outcomes) -> Self {
        Self {
            outcomes,
            ..Self::default()
        }
    }

    /// The head of `target`'s last review in this Ruvi. Without one the
    /// daemon says where the next review starts.
    pub(crate) fn since(&self, target: &Target) -> Option<String> {
        let agents = lock(&self.agents);
        agents.get(&agent_of(target)).map(|p| p.head.clone())
    }

    /// Ruvi opened `review`, which proposes `files` of `work`. It has no map
    /// yet.
    pub(crate) fn opened(&self, review: u64, (work, files): (Arc<Work>, Review), pull: Pull) {
        self.tests.opened(OpenedReview {
            work,
            review,
            files,
            raw_nodes: Vec::new(),
            nodes: Vec::new(),
            accepted: self.accepted.clone(),
            outcomes: self.outcomes.clone(),
            checks: self.checks.clone(),
            pull,
        });
    }

    /// `target`'s work up to `head` needs no review from the user.
    pub(crate) async fn reviewed(&self, target: &Target, head: String) {
        self.advance(target, head, None);
        self.save_now(agent_of(target)).await;
    }

    /// Review `review` of `target`'s work from `base` to `head` waits for
    /// the user.
    pub(crate) async fn proposed(&self, target: &Target, review: u64, base: &str, head: String) {
        self.advance(target, head, Some((review, base.to_owned())));
        self.save_now(agent_of(target)).await;
    }

    fn advance(&self, target: &Target, head: String, open: Option<(u64, String)>) {
        let mut agents = lock(&self.agents);
        let progress = agents.entry(agent_of(target)).or_insert_with(|| Progress {
            target: target.clone(),
            head: String::new(),
            open: BTreeMap::new(),
        });
        progress.head = head;
        progress.open.extend(open);
    }

    /// Takes a `review/resolved`: the user is done with that review, and the
    /// others it touches are joined and tested again.
    pub(crate) fn resolved(&self, host: &Host, params: &Value) {
        self.accepted.resolved(params);
        let Some(review) = params["review"].as_u64() else {
            return;
        };
        let agent = lock(&self.agents)
            .iter_mut()
            .find_map(|(agent, p)| p.open.remove(&review).map(|_| agent.clone()));
        let Some(agent) = agent else {
            return;
        };
        let sent = went_to_pull_request(params);
        match self.tests.waiting(review) {
            // The other agents get it once it is in the user's files.
            Some(opened) if sent => self.sent.resolved(&opened, params),
            Some(opened) => self.shared.accepted(host, opened, params),
            None => {}
        }
        let saved = self.save_in_background(agent.clone(), sent);
        let touched = self.tests.ended(agent, review, params);
        if touched.is_empty() {
            return;
        }
        let (tests, host) = (self.tests.clone(), host.clone());
        tokio::spawn(async move {
            // The daemon joins from how far the user is done.
            let _ = saved.await;
            tests.again(&host, &touched);
        });
    }

    /// Takes a `review/undone`: code accepted in a finished review left the
    /// user's files or came back, so the open reviews are joined and tested
    /// again without it or with it.
    pub(crate) fn undone(&self, host: &Host, params: &Value) {
        self.accepted.undone(params);
        self.shared.undone(params);
        if let Some(review) = params["review"].as_u64() {
            self.tests.again(host, &self.tests.count_on(review));
        }
    }

    async fn save_now(&self, agent: Agent) {
        if let Err(err) = self.save_in_background(agent, false).await {
            eprintln!("ruvi-harness: how far the review got is not saved: {err}");
        }
    }

    fn save_in_background(&self, agent: Agent, sent: bool) -> tokio::task::JoinHandle<()> {
        let reviews = self.clone();
        tokio::task::spawn_blocking(move || reviews.save(&agent, sent))
    }

    /// Tells the daemon how far the user is done with `agent`'s work, and
    /// with `sent` also what its pull request has.
    fn save(&self, agent: &Agent, sent: bool) {
        let _saving = lock(&self.saving);
        let Some((target, head)) = lock(&self.agents)
            .get(agent)
            .map(|p| (p.target.clone(), p.done().to_owned()))
        else {
            return;
        };
        let code = self.sent.of(&target).filter(|_| sent);
        let mut params = json!({
            "repoPath": target.project_root,
            "id": target.id,
            "head": head,
        });
        if let Some(code) = &code {
            params["pullRequest"] = json!(code);
        }
        match DaemonClient::new(&target.socket).call("chat/reviewed", &params) {
            Ok(_) => {
                if let Some(code) = &code {
                    self.sent.saved(&target, code);
                }
            }
            Err(err) => eprintln!("ruvi-harness: how far the review got is not saved: {err}"),
        }
    }
}
