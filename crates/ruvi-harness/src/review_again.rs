//! Tests the open reviews again when the accepted line moves
//! (`docs/collective-design.md` §8).
//!
//! Proofs run on the user's files with the agent's work joined in, so a
//! review that ends can change what every other open one was tested on.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use ruvi_harnessd::proofs::{GATES_NODE_ID, PROOFS_TAG};
use serde_json::{Value, json};
use tokio::sync::Mutex as Turn;

use crate::host::Host;
use crate::protocol::methods;
use crate::review_heads::{Agent, lock};
use crate::review_proofs::{OpenedReview, prove};

/// The checks' box while the tests run again.
const AGAIN_TITLE: &str = "Testing again";
const AGAIN_BODY: &str =
    "The code this review joins changed. The test results on this map are from before that.";

/// One open review whose map shows proofs.
struct Tested {
    opened: Arc<OpenedReview>,
    agent: Agent,
    /// Grows each time what the review is tested on changes.
    wanted: u64,
    /// Whether a task is on it.
    running: bool,
    /// The nodes its last run put on the map.
    shown: BTreeSet<String>,
}

#[derive(Default)]
struct State {
    /// By review, the oldest first.
    open: BTreeMap<u64, Tested>,
    /// The daemon runs one proof of an agent at a time.
    turns: HashMap<Agent, Arc<Turn<()>>>,
}

/// The open reviews that are tested.
#[derive(Clone, Default)]
pub(crate) struct Tests(Arc<Mutex<State>>);

impl Tests {
    /// Tests `opened`, and again whenever its files change, until it ends.
    pub(crate) fn start(&self, host: &Host, opened: OpenedReview) {
        let Some(review) = opened.review.as_u64() else {
            return;
        };
        let target = &opened.target;
        let tested = Tested {
            agent: resolve((target.project_root.clone(), target.id.clone())),
            opened: Arc::new(opened),
            wanted: 0,
            running: false,
            shown: BTreeSet::new(),
        };
        lock(&self.0).open.insert(review, tested);
        self.again(host, &[review]);
    }

    /// Takes the `review/resolved` of `agent`'s `review` and returns the
    /// reviews to test again: all of the project when code was accepted, and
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
        let touched = state.open.iter().filter(|(id, other)| {
            (accepted && other.agent.0 == agent.0) || (other.agent == agent && **id > review)
        });
        touched.map(|(id, _)| *id).collect()
    }

    /// Takes a `ui/flow/closed`: without its map a review's results have
    /// nowhere to go.
    pub(crate) fn closed(&self, params: &Value) {
        let flow = &params["flow"];
        lock(&self.0).open.retain(|_, t| t.opened.flow != *flow);
    }

    /// Tests `reviews` on the files as they are now. A run that is already
    /// going is out of date, and starts over when it ends.
    pub(crate) fn again(&self, host: &Host, reviews: &[u64]) {
        let mut state = lock(&self.0);
        for review in reviews {
            let Some(tested) = state.open.get_mut(review) else {
                continue;
            };
            tested.wanted += 1;
            if !std::mem::replace(&mut tested.running, true) {
                let (tests, host, review) = (self.clone(), host.clone(), *review);
                tokio::spawn(async move { tests.run(&host, review).await });
            }
        }
    }

    /// Runs the proofs of `review` until they are up to date or it ends.
    async fn run(&self, host: &Host, review: u64) {
        loop {
            let Some((opened, turn, shown)) = self.next(review) else {
                return;
            };
            if shown {
                update(
                    host,
                    &opened.flow,
                    &json!({ "upsertNodes": [again_node()] }),
                )
                .await;
            }
            let _turn = turn.lock().await;
            // Read here: what changed while this waited is in this run.
            let Some(wanted) = self.wanted(review) else {
                return;
            };
            let (nodes, groups) = prove(host, &opened).await;
            if self.wanted(review) == Some(wanted) {
                let Some(gone) = self.show(review, &nodes) else {
                    return;
                };
                let change = change(&opened, nodes, &groups, gone);
                update(host, &opened.flow, &change).await;
            }
            if self.up_to_date(review, wanted) {
                return;
            }
        }
    }

    /// The review, its agent's turn, and whether its map has results.
    fn next(&self, review: u64) -> Option<(Arc<OpenedReview>, Arc<Turn<()>>, bool)> {
        let mut state = lock(&self.0);
        let tested = state.open.get(&review)?;
        let (opened, agent) = (Arc::clone(&tested.opened), tested.agent.clone());
        let shown = !tested.shown.is_empty();
        let turn = Arc::clone(state.turns.entry(agent).or_default());
        Some((opened, turn, shown))
    }

    fn wanted(&self, review: u64) -> Option<u64> {
        lock(&self.0).open.get(&review).map(|t| t.wanted)
    }

    /// Notes that `nodes` are on the map now, and returns the ids of the ones
    /// the run before put there and this one did not.
    fn show(&self, review: u64, nodes: &[Value]) -> Option<BTreeSet<String>> {
        let mut state = lock(&self.0);
        let tested = state.open.get_mut(&review)?;
        let now: BTreeSet<String> = nodes
            .iter()
            .filter_map(|node| node["id"].as_str().map(str::to_owned))
            .collect();
        // The box that said "testing again" takes the place of the checks.
        let mut before = std::mem::replace(&mut tested.shown, now.clone());
        if !before.is_empty() {
            before.insert(GATES_NODE_ID.to_owned());
        }
        Some(before.difference(&now).cloned().collect())
    }

    /// Whether nothing changed since `wanted`; the review's task ends then.
    fn up_to_date(&self, review: u64, wanted: u64) -> bool {
        lock(&self.0).open.get_mut(&review).is_none_or(|tested| {
            tested.running = tested.wanted != wanted;
            !tested.running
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
