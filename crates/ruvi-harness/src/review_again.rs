//! Joins and tests the open reviews again when the accepted line moves
//! (`docs/collective-design.md` §8).
//!
//! A review is the agent's work joined with the user's files, and its proofs
//! run on that. So a review that ends can change every other open one.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ruvi_harnessd::proofs::GATES_NODE_ID;
use ruvi_plugin_sdk::protocol::{Level, methods};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};
use tokio::sync::Mutex as Turn;

use crate::review_heads::{Agent, lock};
#[cfg(test)]
use crate::review_proofs::AGAIN_TITLE;
use crate::review_proofs::{
    OpenedReview, PROOF_LOG_ACTION_ID, PROOF_RETRY_ACTION_ID, ProofResult, again_node,
    open_log_view, proof_change, prove,
};
use crate::review_rejoin::{
    REJOIN_ACTION_ID, REJOIN_STALE_NODE_ID, RejoinOutcome, StaleReason, changed_nodes, rejoin,
    replace_opened, stale_chat_note, stale_node, stale_warning,
};
use crate::review_words::{WRITING, ask};

/// One open review.
struct Waiting {
    opened: Arc<OpenedReview>,
    agent: Agent,
    /// Its map, while it is open.
    flow: Option<Value>,
    /// Grows each time the files it is joined with change.
    wanted: u64,
    /// Whether a task joins it, and whether one tests it.
    joining: bool,
    testing: bool,
    /// Whether the last rejoin failed or left all proposed files held.
    stale: bool,
    /// The nodes its last tests put on the map.
    shown: BTreeSet<String>,
    /// Unclipped proof error lines from the most recent proof run.
    proof_errors: Vec<String>,
}

#[derive(Default)]
struct State {
    /// By review, the oldest first.
    open: BTreeMap<u64, Waiting>,
    /// The daemon runs one proof of an agent at a time.
    turns: HashMap<Agent, Arc<Turn<()>>>,
    /// The project of each finished review with accepted code.
    accepted: HashMap<u64, PathBuf>,
}

/// The reviews that wait for the user.
#[derive(Clone, Default)]
pub(crate) struct Tests(Arc<Mutex<State>>);

impl Tests {
    /// Keeps `opened` up to date with the user's files until it ends.
    pub(crate) fn opened(&self, opened: OpenedReview) {
        let target = &opened.work.target;
        let waiting = Waiting {
            agent: resolve((target.project_root.clone(), target.id.clone())),
            flow: None,
            wanted: 0,
            joining: false,
            testing: false,
            stale: false,
            shown: BTreeSet::new(),
            proof_errors: Vec::new(),
            opened: Arc::new(opened),
        };
        let review = waiting.opened.review;
        lock(&self.0).open.insert(review, waiting);
    }

    /// `review` has a map, `flow`, so it is tested. Of `nodes`, the first are
    /// as the daemon sent them, the others as the map shows them.
    pub(crate) fn mapped(
        &self,
        host: &Host,
        review: u64,
        flow: &Value,
        (raw_nodes, nodes): (Vec<Value>, Vec<Value>),
    ) {
        if let Some(waiting) = lock(&self.0).open.get_mut(&review) {
            waiting.flow = Some(flow.clone());
            let opened = Arc::make_mut(&mut waiting.opened);
            (opened.raw_nodes, opened.nodes) = (raw_nodes, nodes);
        }
        self.test(host, review);
    }

    /// Has the agent of `review` explain its work on its map, or with
    /// `kept_only` shows what it explained before.
    pub(crate) fn explain(&self, host: &Host, review: u64, kept_only: bool) {
        let Some(opened) = self.waiting(review) else {
            return;
        };
        if !kept_only {
            opened.outcomes.explained(review, Some(WRITING.to_owned()));
        }
        let (tests, host) = (self.clone(), host.clone());
        tokio::spawn(async move {
            let words = ask(&opened, kept_only).await;
            opened.outcomes.explained(review, words.note.clone());
            tests
                .show_nodes(&host, review, false, |now| words.add_to(&mut now.raw_nodes))
                .await;
        });
    }

    /// Takes the `review/resolved` of `agent`'s `review` and returns the
    /// reviews it touches: all of the project when code was accepted, and
    /// otherwise the agent's later ones, which counted on this one.
    pub(crate) fn ended(&self, agent: Agent, review: u64, params: &Value) -> Vec<u64> {
        let agent = resolve(agent);
        let mut state = lock(&self.0);
        state.open.remove(&review);
        let accepted = params["applied"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|file| file["acceptedHunks"].as_u64().is_some_and(|n| n > 0));
        if accepted {
            state.accepted.insert(review, agent.0.clone());
        }
        let touched = state.open.iter().filter(|(id, other)| {
            (accepted && other.agent.0 == agent.0) || (other.agent == agent && **id > review)
        });
        touched.map(|(id, _)| *id).collect()
    }

    /// Review `review`, while it waits for the user.
    pub(crate) fn waiting(&self, review: u64) -> Option<Arc<OpenedReview>> {
        let state = lock(&self.0);
        state.open.get(&review).map(|w| Arc::clone(&w.opened))
    }

    /// The open reviews that count on the code accepted in `review`: all of
    /// its project.
    pub(crate) fn count_on(&self, review: u64) -> Vec<u64> {
        let state = lock(&self.0);
        let Some(project) = state.accepted.get(&review) else {
            return Vec::new();
        };
        let open = state.open.iter();
        open.filter(|(_, waiting)| waiting.agent.0 == *project)
            .map(|(id, _)| *id)
            .collect()
    }

    /// Takes a `ui/flow/closed`: without its map a review's results have
    /// nowhere to go, so it is only joined from now on.
    pub(crate) fn closed(&self, params: &Value) {
        for waiting in lock(&self.0).open.values_mut() {
            waiting.flow.take_if(|flow| *flow == params["flow"]);
        }
    }

    /// Joins `reviews` with the files as they are now, and tests them. What
    /// is already going is out of date, and starts over when it ends.
    pub(crate) fn again(&self, host: &Host, reviews: &[u64]) {
        let mut state = lock(&self.0);
        for review in reviews {
            let Some(waiting) = state.open.get_mut(review) else {
                continue;
            };
            waiting.wanted += 1;
            if !std::mem::replace(&mut waiting.joining, true) {
                let (tests, host, review) = (self.clone(), host.clone(), *review);
                tokio::spawn(async move { tests.join(&host, review).await });
            }
        }
    }

    /// Takes a `ui/flow/action` of an open review's walkthrough: Rejoin,
    /// View proof log, or Retry proofs.
    pub(crate) fn action(&self, host: &Host, params: &Value) {
        let flow = &params["flow"];
        match params["action"].as_str() {
            Some(REJOIN_ACTION_ID) => {
                if let Some((review, _)) = self.flow_state(flow) {
                    self.again(host, &[review]);
                }
            }
            Some(PROOF_LOG_ACTION_ID) => {
                let Some((review, errors)) = self.flow_state(flow) else {
                    return;
                };
                let host = host.clone();
                tokio::spawn(async move { open_log_view(&host, review, &errors).await });
            }
            Some(PROOF_RETRY_ACTION_ID) => {
                let review = {
                    let mut state = lock(&self.0);
                    state
                        .open
                        .iter_mut()
                        .find(|(_, w)| w.flow.as_ref() == Some(flow) && !w.stale)
                        .map(|(&id, w)| {
                            w.wanted += 1;
                            id
                        })
                };
                if let Some(review) = review {
                    self.test(host, review);
                }
            }
            _ => {}
        }
    }

    fn flow_state(&self, flow: &Value) -> Option<(u64, Vec<String>)> {
        let state = lock(&self.0);
        let entry = state
            .open
            .iter()
            .find(|(_, w)| w.flow.as_ref() == Some(flow));
        entry.map(|(&id, w)| (id, w.proof_errors.clone()))
    }

    /// Joins `review` until it is up to date, and has it tested unless rejoin
    /// failed or left all proposed files held.
    async fn join(&self, host: &Host, review: u64) {
        let stale = loop {
            let Some((opened, wanted)) = self.current(review) else {
                return;
            };
            let stale = match rejoin(host, &opened).await {
                RejoinOutcome::Updated(joined) => {
                    self.joined(host, *joined).await;
                    false
                }
                RejoinOutcome::Unchanged => {
                    self.clear_stale(host, &opened).await;
                    false
                }
                RejoinOutcome::AllHeld(joined) => {
                    self.mark_stale(host, Some(*joined), &opened, &StaleReason::AllHeld)
                        .await;
                    true
                }
                RejoinOutcome::Failed(err) => {
                    eprintln!("ruvi-harness: review {review} was not updated: {err}");
                    self.mark_stale(host, None, &opened, &StaleReason::Failed(err))
                        .await;
                    true
                }
            };
            let done = lock(&self.0).open.get_mut(&review).is_none_or(|waiting| {
                waiting.joining = waiting.wanted != wanted;
                !waiting.joining
            });
            if done {
                break stale;
            }
        };
        if !stale {
            self.test(host, review);
        }
    }

    /// Ruvi shows `joined` now: its map and its chat follow.
    async fn joined(&self, host: &Host, joined: OpenedReview) {
        let review = joined.review;
        self.show_nodes(host, review, true, |now| replace_opened(now, joined))
            .await;
    }

    /// Lets `change` change `review` as it is now, and shows the nodes that
    /// differ then.
    async fn show_nodes(
        &self,
        host: &Host,
        review: u64,
        clear_stale: bool,
        change: impl FnOnce(&mut OpenedReview) + Send,
    ) {
        let (opened, flow, nodes, was_stale) = {
            let mut state = lock(&self.0);
            let Some(waiting) = state.open.get_mut(&review) else {
                return;
            };
            let nodes = apply_change(waiting, change);
            let was_stale = clear_stale && std::mem::replace(&mut waiting.stale, false);
            (
                Arc::clone(&waiting.opened),
                waiting.flow.clone(),
                nodes,
                was_stale,
            )
        };
        if let Some(flow) = flow.filter(|_| !nodes.is_empty() || was_stale) {
            let mut patch = json!({});
            if !nodes.is_empty() {
                patch["upsertNodes"] = json!(opened.mutations.changed(&flow, nodes));
            }
            if was_stale {
                patch["removeNodes"] = json!([REJOIN_STALE_NODE_ID]);
            }
            update(host, &flow, &patch).await;
        }
    }

    /// Clears a prior stale warning once rejoin confirms the review is current.
    async fn clear_stale(&self, host: &Host, opened: &OpenedReview) {
        let flow = {
            let mut state = lock(&self.0);
            let Some(waiting) = state.open.get_mut(&opened.review) else {
                return;
            };
            if !std::mem::replace(&mut waiting.stale, false) {
                return;
            }
            waiting.flow.clone()
        };
        let note = opened.work.note(opened.review, &opened.files);
        opened.outcomes.updated(opened.review, note);
        if let Some(flow) = flow {
            let patch = json!({ "removeNodes": [REJOIN_STALE_NODE_ID] });
            update(host, &flow, &patch).await;
        }
    }

    /// Surfaces a failed or all-held rejoin on the walkthrough map, in the chat
    /// review block, and via `ui/notify` when the map is closed.
    async fn mark_stale(
        &self,
        host: &Host,
        joined: Option<OpenedReview>,
        opened: &OpenedReview,
        reason: &StaleReason,
    ) {
        let (opened, flow, mut nodes) = {
            let mut state = lock(&self.0);
            let Some(waiting) = state.open.get_mut(&opened.review) else {
                return;
            };
            waiting.stale = true;
            let nodes = joined.map_or_else(Vec::new, |j| {
                apply_change(waiting, |n| replace_opened(n, j))
            });
            (Arc::clone(&waiting.opened), waiting.flow.clone(), nodes)
        };
        opened
            .outcomes
            .updated(opened.review, stale_chat_note(&opened, reason));
        if let Some(flow) = flow {
            nodes = opened.mutations.changed(&flow, nodes);
            nodes.push(stale_node(&opened, reason));
            update(host, &flow, &json!({ "upsertNodes": nodes })).await;
        } else {
            let msg = stale_warning(&opened, reason);
            crate::plugin::show(host, true, Level::Warn, msg).await;
        }
    }

    /// Tests `review`, unless a task already does, it is stale, or it has no map.
    fn test(&self, host: &Host, review: u64) {
        let mut state = lock(&self.0);
        let Some(waiting) = state.open.get_mut(&review) else {
            return;
        };
        if !waiting.stale
            && waiting.flow.is_some()
            && !std::mem::replace(&mut waiting.testing, true)
        {
            let (tests, host) = (self.clone(), host.clone());
            tokio::spawn(async move { tests.run(&host, review).await });
        }
    }

    /// Runs the proofs of `review` until they are up to date, or it or its
    /// map is gone.
    async fn run(&self, host: &Host, review: u64) {
        while let Some((flow, turn, shown)) = self.next(review) {
            if shown {
                update(host, &flow, &json!({ "upsertNodes": [again_node()] })).await;
            }
            let _turn = turn.lock().await;
            // Read here: what changed while this waited is in this run.
            let Some((opened, wanted)) = self.current(review) else {
                return;
            };
            let ProofResult {
                nodes,
                groups,
                errors,
            } = prove(host, &opened).await;
            // Read again: the agent may have explained the nodes since.
            if let Some((opened, _)) = self.current(review).filter(|(_, now)| *now == wanted) {
                let Some(gone) = self.show(review, &nodes, errors) else {
                    return;
                };
                let change = proof_change(&opened, nodes, &groups, gone);
                update(host, &flow, &change).await;
            }
            if self.tested(review, wanted) {
                return;
            }
        }
    }

    /// The map of `review`, its agent's turn, and whether the map has
    /// results. Without a map or when stale, its tests end.
    fn next(&self, review: u64) -> Option<(Value, Arc<Turn<()>>, bool)> {
        let mut state = lock(&self.0);
        let waiting = state.open.get_mut(&review)?;
        if waiting.stale {
            waiting.testing = false;
            return None;
        }
        let Some(flow) = waiting.flow.clone() else {
            waiting.testing = false;
            return None;
        };
        let (agent, shown) = (waiting.agent.clone(), !waiting.shown.is_empty());
        let turn = Arc::clone(state.turns.entry(agent).or_default());
        Some((flow, turn, shown))
    }

    /// The review as it is now, and which state of the files that is.
    fn current(&self, review: u64) -> Option<(Arc<OpenedReview>, u64)> {
        let state = lock(&self.0);
        let waiting = state.open.get(&review)?;
        Some((Arc::clone(&waiting.opened), waiting.wanted))
    }

    /// Notes that `nodes` are on the map now, stores full `errors`, and returns
    /// the ids of the nodes the run before put there and this one did not.
    fn show(&self, review: u64, nodes: &[Value], errors: Vec<String>) -> Option<BTreeSet<String>> {
        let mut state = lock(&self.0);
        let waiting = state.open.get_mut(&review)?;
        waiting.proof_errors = errors;
        let now: BTreeSet<String> = nodes
            .iter()
            .filter_map(|node| node["id"].as_str().map(str::to_owned))
            .collect();
        // The box that said "testing again" takes the place of the checks.
        let mut before = std::mem::replace(&mut waiting.shown, now.clone());
        if !before.is_empty() {
            before.insert(GATES_NODE_ID.to_owned());
        }
        Some(before.difference(&now).cloned().collect())
    }

    /// Whether nothing changed since `wanted` (or the review became stale);
    /// the tests end then.
    fn tested(&self, review: u64, wanted: u64) -> bool {
        lock(&self.0).open.get_mut(&review).is_none_or(|waiting| {
            waiting.testing = !waiting.stale && waiting.wanted != wanted;
            !waiting.testing
        })
    }
}

/// Applies `change` to `waiting.opened` and returns non-proof nodes that changed.
fn apply_change(waiting: &mut Waiting, change: impl FnOnce(&mut OpenedReview)) -> Vec<Value> {
    let before = waiting.opened.nodes.clone();
    let opened = Arc::make_mut(&mut waiting.opened);
    change(opened);
    let raw_nodes = std::mem::take(&mut opened.raw_nodes);
    let mut nodes = changed_nodes(opened, raw_nodes, &before);
    nodes.retain(|n| {
        !n["id"]
            .as_str()
            .is_some_and(|id| waiting.shown.contains(id))
    });
    nodes
}

/// `agent` with its project's folder without symbolic links.
fn resolve((root, id): Agent) -> Agent {
    (root.canonicalize().unwrap_or(root), id)
}

async fn update(host: &Host, flow: &Value, change: &Value) {
    let mut params = change.clone();
    params["flow"] = flow.clone();
    // The walkthrough may be closed by now; nothing else to tell.
    let _ = host
        .request::<_, Value>(methods::UI_FLOW_UPDATE, &params)
        .await;
}

#[cfg(test)]
#[path = "review_again_tests.rs"]
mod tests;
