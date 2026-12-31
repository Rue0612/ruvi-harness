//! Joins and tests the open reviews again when the accepted line moves
//! (`docs/collective-design.md` §8).
//!
//! A review is the agent's work joined with the user's files, and its proofs
//! run on that. So a review that ends can change every other open one.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ruvi_harnessd::proofs::{GATES_NODE_ID, PROOFS_TAG};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};
use tokio::sync::Mutex as Turn;

use ruvi_plugin_sdk::protocol::methods;

use crate::review_heads::{Agent, lock};
use crate::review_proofs::{OpenedReview, prove};
use crate::review_pull_text::Pull;
use crate::review_rejoin::{changed_nodes, rejoin};
use crate::review_sent::went_to_pull_request;
use crate::review_stop::{new_run, stop, stop_if_outdated};
use crate::review_words::{WRITING, ask};

/// The checks' box while the tests run again.
const AGAIN_TITLE: &str = "Testing again";
const AGAIN_BODY: &str =
    "The code this review joins changed. The test results on this map are from before that.";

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
    /// The tests that run now, and the `wanted` they are of.
    running: Option<(String, u64)>,
    /// The nodes its last tests put on the map.
    shown: BTreeSet<String>,
}

impl Waiting {
    /// Stops the tests that run now, which nobody waits for.
    fn stop(&self) {
        if let Some((run, _)) = &self.running {
            stop(&self.opened.work.target, run);
        }
    }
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
            running: None,
            shown: BTreeSet::new(),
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
        self.tell_pull_request(host, review);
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
                .show_nodes(&host, review, |now| {
                    words.add_to(&mut now.raw_nodes);
                    (now.pull.title, now.pull.text) = (words.pull_title, words.pull_text);
                })
                .await;
            tests.tell_pull_request(&host, review);
        });
    }

    /// Tells Ruvi what the pull request of `review` says now, unless it knows.
    fn tell_pull_request(&self, host: &Host, review: u64) {
        let mut state = lock(&self.0);
        let Some(waiting) = state.open.get_mut(&review) else {
            return;
        };
        let opened = Arc::make_mut(&mut waiting.opened);
        let now = opened.pull.wire(&opened.work, &opened.nodes);
        if now == opened.pull.told {
            return;
        }
        opened.pull.told = now.clone();
        let host = host.clone();
        tokio::spawn(async move {
            let params = json!({ "review": review, "changes": [], "pullRequest": now });
            let told = host.request::<_, Value>(methods::REVIEW_UPDATE, &params);
            if let Err(err) = told.await {
                let why = err.message;
                eprintln!("ruvi-harness: review {review} has no text for its pull request: {why}");
            }
        });
    }

    /// Takes the `review/resolved` of `agent`'s `review` and returns the
    /// reviews it touches: all of the project when code was accepted, all of
    /// the agent's when that went to a pull request, and otherwise the
    /// agent's later ones, which counted on this one.
    pub(crate) fn ended(&self, agent: Agent, review: u64, params: &Value) -> Vec<u64> {
        let agent = resolve(agent);
        let mut state = lock(&self.0);
        if let Some(waiting) = state.open.remove(&review) {
            waiting.stop();
        }
        let accepted = params["applied"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|file| file["acceptedHunks"].as_u64().is_some_and(|n| n > 0));
        let sent = went_to_pull_request(params);
        let accepted = accepted && !sent;
        if accepted {
            state.accepted.insert(review, agent.0.clone());
        }
        let touched = state.open.iter().filter(|(id, other)| {
            (accepted && other.agent.0 == agent.0)
                || (other.agent == agent && (sent || **id > review))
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
    /// nowhere to go, so its tests stop and it is only joined from now on.
    pub(crate) fn closed(&self, params: &Value) {
        for waiting in lock(&self.0).open.values_mut() {
            let gone = waiting.flow.take_if(|flow| *flow == params["flow"]);
            if gone.is_some() && waiting.running.is_some() {
                // Another map of it needs tests of its own.
                waiting.wanted += 1;
                waiting.stop();
            }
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

    /// Joins `review` until it is up to date, and has it tested.
    async fn join(&self, host: &Host, review: u64) {
        loop {
            let Some((opened, wanted)) = self.current(review) else {
                return;
            };
            match rejoin(host, &opened).await {
                Ok(Some(joined)) => self.joined(host, joined).await,
                Ok(None) => {}
                // Ruvi refuses to apply what is out of date.
                Err(err) => eprintln!("ruvi-harness: review {review} was not updated: {err}"),
            }
            if let Some((opened, run)) = self.outdated(review) {
                stop_if_outdated(host, &opened, &run).await;
            }
            let done = lock(&self.0).open.get_mut(&review).is_none_or(|waiting| {
                waiting.joining = waiting.wanted != wanted;
                !waiting.joining
            });
            if done {
                break;
            }
        }
        self.test(host, review);
    }

    /// Ruvi shows `joined` now: its map and its chat follow.
    async fn joined(&self, host: &Host, joined: OpenedReview) {
        let review = joined.review;
        self.show_nodes(host, review, |now| {
            // The agent may have explained the review since it was read.
            let raw_nodes = std::mem::take(&mut now.raw_nodes);
            let before = std::mem::take(&mut now.pull);
            *now = joined;
            now.raw_nodes = raw_nodes;
            now.pull = Pull {
                on: now.pull.on.take(),
                told: now.pull.told.take(),
                ..before
            };
        })
        .await;
        self.tell_pull_request(host, review);
    }

    /// Lets `change` change `review` as it is now, and shows the nodes that
    /// differ then.
    async fn show_nodes(
        &self,
        host: &Host,
        review: u64,
        change: impl FnOnce(&mut OpenedReview) + Send,
    ) {
        let (opened, flow, nodes) = {
            let mut state = lock(&self.0);
            let Some(waiting) = state.open.get_mut(&review) else {
                return;
            };
            let before = waiting.opened.nodes.clone();
            let opened = Arc::make_mut(&mut waiting.opened);
            change(opened);
            let raw_nodes = std::mem::take(&mut opened.raw_nodes);
            let mut nodes = changed_nodes(opened, raw_nodes, &before);
            // The tests put these there.
            nodes.retain(|node| {
                let id = node["id"].as_str();
                !id.is_some_and(|id| waiting.shown.contains(id))
            });
            (Arc::clone(&waiting.opened), waiting.flow.clone(), nodes)
        };
        if let Some(flow) = flow.filter(|_| !nodes.is_empty()) {
            let nodes = opened.mutations.changed(&flow, nodes);
            update(host, &flow, &json!({ "upsertNodes": nodes })).await;
        }
    }

    /// Tests `review`, unless a task already does or it has no map.
    fn test(&self, host: &Host, review: u64) {
        let mut state = lock(&self.0);
        let Some(waiting) = state.open.get_mut(&review) else {
            return;
        };
        if waiting.flow.is_some() && !std::mem::replace(&mut waiting.testing, true) {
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
            let Some((opened, flow, run, wanted)) = self.begin(review) else {
                return;
            };
            let (nodes, groups) = prove(host, &opened, &run).await;
            // Read again: the agent may have explained the nodes since.
            if let Some(opened) = self.finished(review, wanted) {
                let Some(gone) = self.show(review, &nodes) else {
                    return;
                };
                self.tested_with(review, &nodes);
                let change = change(&opened, nodes, &groups, gone);
                update(host, &flow, &change).await;
                self.tell_pull_request(host, review);
            }
            if self.tested(review, wanted) {
                return;
            }
        }
    }

    /// The last tests of `review` gave `nodes`.
    fn tested_with(&self, review: u64, nodes: &[Value]) {
        if let Some(waiting) = lock(&self.0).open.get_mut(&review) {
            let opened = Arc::make_mut(&mut waiting.opened);
            nodes.clone_into(&mut opened.pull.tests);
        }
    }

    /// The map of `review`, its agent's turn, and whether the map has
    /// results. Without a map its tests end.
    fn next(&self, review: u64) -> Option<(Value, Arc<Turn<()>>, bool)> {
        let mut state = lock(&self.0);
        let waiting = state.open.get_mut(&review)?;
        let Some(flow) = waiting.flow.clone() else {
            waiting.testing = false;
            return None;
        };
        let (agent, shown) = (waiting.agent.clone(), !waiting.shown.is_empty());
        let turn = Arc::clone(state.turns.entry(agent).or_default());
        Some((flow, turn, shown))
    }

    /// Notes that the tests of `review` start: the review as it is now, its
    /// map, the name of the run and which state of the files it is of.
    /// Without a map its tests end.
    fn begin(&self, review: u64) -> Option<(Arc<OpenedReview>, Value, String, u64)> {
        let mut state = lock(&self.0);
        let waiting = state.open.get_mut(&review)?;
        let Some(flow) = waiting.flow.clone() else {
            waiting.testing = false;
            return None;
        };
        let run = new_run();
        waiting.running = Some((run.clone(), waiting.wanted));
        Some((Arc::clone(&waiting.opened), flow, run, waiting.wanted))
    }

    /// Notes that the tests of `review` ended: the review as it is now, unless
    /// the files changed since `wanted`.
    fn finished(&self, review: u64, wanted: u64) -> Option<Arc<OpenedReview>> {
        let mut state = lock(&self.0);
        let waiting = state.open.get_mut(&review)?;
        waiting.running = None;
        (waiting.wanted == wanted).then(|| Arc::clone(&waiting.opened))
    }

    /// The tests of `review` that run now and are of files from before.
    fn outdated(&self, review: u64) -> Option<(Arc<OpenedReview>, String)> {
        let state = lock(&self.0);
        let waiting = state.open.get(&review)?;
        let (run, of) = waiting.running.as_ref()?;
        (*of != waiting.wanted).then(|| (Arc::clone(&waiting.opened), run.clone()))
    }

    /// The review as it is now, and which state of the files that is.
    fn current(&self, review: u64) -> Option<(Arc<OpenedReview>, u64)> {
        let state = lock(&self.0);
        let waiting = state.open.get(&review)?;
        Some((Arc::clone(&waiting.opened), waiting.wanted))
    }

    /// Notes that `nodes` are on the map now, and returns the ids of the ones
    /// the run before put there and this one did not.
    fn show(&self, review: u64, nodes: &[Value]) -> Option<BTreeSet<String>> {
        let mut state = lock(&self.0);
        let waiting = state.open.get_mut(&review)?;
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

    /// Whether nothing changed since `wanted`; the tests end then.
    fn tested(&self, review: u64, wanted: u64) -> bool {
        lock(&self.0).open.get_mut(&review).is_none_or(|waiting| {
            waiting.testing = waiting.wanted != wanted;
            !waiting.testing
        })
    }
}

/// `agent` with its project's folder without symbolic links.
fn resolve((root, id): Agent) -> Agent {
    (root.canonicalize().unwrap_or(root), id)
}

/// The `ui/flow/update` that shows `nodes` and takes `gone` off the map. A
/// test that the walkthrough had before any proof goes back to how it was.
fn change(
    opened: &OpenedReview,
    mut nodes: Vec<Value>,
    groups: &[Value],
    gone: BTreeSet<String>,
) -> Value {
    let mut remove = Vec::new();
    let again = !gone.is_empty();
    for id in gone {
        match opened.nodes.iter().find(|node| node["id"] == *id) {
            Some(node) => nodes.push(node.clone()),
            None => remove.push(id),
        }
    }
    let mut change = json!({ "upsertNodes": nodes });
    if !remove.is_empty() {
        change["removeNodes"] = json!(remove);
    }
    if again || !groups.is_empty() {
        // Ruvi counts and colors the tests group from its nodes.
        change["groups"] = json!(groups);
    }
    change
}

fn again_node() -> Value {
    json!({
        "id": GATES_NODE_ID,
        "title": AGAIN_TITLE,
        "body": AGAIN_BODY,
        "kind": "explain",
        "target": { "kind": "none" },
        "tags": [PROOFS_TAG],
    })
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
