//! Mutation testing from the review map (`docs/reviewer-design.md` §3): its
//! "Test the tests" node runs `review/mutants` and adds what each broken
//! function showed to that function's node.
//!
//! It runs in the background: each function costs a build.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::walkthrough::{MAX_NODE_BODY_CHARS, MUTATE_ACTION_ID, MUTATE_NODE_ID, clip};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::chat::Target;
use crate::review_words::with_line;
use ruvi_plugin_sdk::protocol::methods;

/// Daemon method that runs the mutants.
const REVIEW_MUTANTS: &str = "review/mutants";
/// The mutation node's body while the daemon works.
const RUNNING_BODY: &str = "Running: each function costs a build. The results show up here.";
/// Filter tag of risk nodes.
const RISK_TAG: &str = "risk";

/// What one review's mutation run needs.
#[derive(Clone)]
struct Mutable {
    target: Target,
    base: String,
    head: String,
    /// The walkthrough's nodes as opened, by id.
    nodes: HashMap<String, Value>,
    running: bool,
}

/// The open walkthroughs that can run mutation testing, by flow id.
#[derive(Clone, Default)]
pub(crate) struct Mutations(Arc<Mutex<HashMap<String, Mutable>>>);

impl Mutations {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Mutable>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Remembers the walkthrough `flow`, opened with `nodes`, when it has
    /// the mutation node.
    pub fn opened(&self, flow: &Value, target: &Target, base: &str, head: &str, nodes: &Value) {
        let nodes: HashMap<String, Value> = nodes
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|node| Some((node["id"].as_str()?.to_owned(), node.clone())))
            .collect();
        if nodes.contains_key(MUTATE_NODE_ID) {
            let mutable = Mutable {
                target: target.clone(),
                base: base.to_owned(),
                head: head.to_owned(),
                nodes,
                running: false,
            };
            self.lock().insert(flow.to_string(), mutable);
        }
    }

    /// The walkthrough `flow` shows `nodes` now.
    pub fn changed(&self, flow: &Value, nodes: &[Value]) {
        if let Some(open) = self.lock().get_mut(&flow.to_string()) {
            let by_id = |node: &Value| Some((node["id"].as_str()?.to_owned(), node.clone()));
            open.nodes.extend(nodes.iter().filter_map(by_id));
        }
    }

    /// `ui/flow/closed`.
    pub fn closed(&self, params: &Value) {
        self.lock().remove(&params["flow"].to_string());
    }

    /// `ui/flow/action`: starts a run, unless one of this walkthrough is
    /// already going.
    pub fn action(&self, host: &Host, params: &Value) {
        if params["action"] != MUTATE_ACTION_ID {
            return;
        }
        let flow = params["flow"].clone();
        let mutable = {
            let mut open = self.lock();
            let Some(mutable) = open.get_mut(&flow.to_string()) else {
                return;
            };
            if std::mem::replace(&mut mutable.running, true) {
                return;
            }
            mutable.clone()
        };
        let (mutations, host) = (self.clone(), host.clone());
        tokio::spawn(async move {
            mutations.run(&host, flow, mutable).await;
        });
    }

    async fn run(&self, host: &Host, flow: Value, mutable: Mutable) {
        update(host, &flow, vec![item(&mutable, RUNNING_BODY, false)]).await;
        let socket = mutable.target.socket.clone();
        let params = json!({
            "repoPath": mutable.target.project_root,
            "id": mutable.target.id,
            "base": mutable.base,
            "head": mutable.head,
        });
        let answer = tokio::task::spawn_blocking(move || {
            DaemonClient::new(socket).call(REVIEW_MUTANTS, &params)
        })
        .await
        .map_err(|err| err.to_string())
        .and_then(|answer| answer.map_err(|err| format!("mutation testing did not run: {err}")));
        let nodes = match answer {
            Ok(answer) => result_nodes(&mutable, &answer),
            Err(why) => vec![item(&mutable, &why, true)],
        };
        if let Some(open) = self.lock().get_mut(&flow.to_string()) {
            open.running = false;
        }
        update(host, &flow, nodes).await;
    }
}

/// The mutation node saying `body`.
fn item(mutable: &Mutable, body: &str, risk: bool) -> Value {
    let mut node = mutable
        .nodes
        .get(MUTATE_NODE_ID)
        .cloned()
        .unwrap_or_default();
    node["body"] = json!(clip(body, MAX_NODE_BODY_CHARS));
    node["kind"] = json!(if risk { "risk" } else { "tip" });
    node
}

/// Each tested function's node with its result added, then the mutation node
/// with the summary and any errors.
fn result_nodes(mutable: &Mutable, answer: &Value) -> Vec<Value> {
    let mut nodes = Vec::new();
    let mut risky = false;
    for result in answer["results"].as_array().into_iter().flatten() {
        let risk = result["risk"] == true;
        risky |= risk;
        let Some(mut node) = result["node"]
            .as_str()
            .and_then(|id| mutable.nodes.get(id))
            .cloned()
        else {
            continue;
        };
        let body = with_line(
            node["body"].as_str().unwrap_or_default(),
            result["sentence"].as_str().unwrap_or_default(),
        );
        node["body"] = json!(clip(&body, MAX_NODE_BODY_CHARS));
        if risk {
            node["kind"] = json!("risk");
            if let Some(tags) = node["tags"].as_array_mut()
                && !tags.iter().any(|t| t == RISK_TAG)
            {
                tags.push(json!(RISK_TAG));
            }
        }
        nodes.push(node);
    }
    let lines: Vec<&str> = std::iter::once(&answer["summary"])
        .chain(answer["errors"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect();
    nodes.push(item(mutable, &lines.join(" "), risky));
    nodes
}

async fn update(host: &Host, flow: &Value, nodes: Vec<Value>) {
    let update = json!({ "flow": flow, "upsertNodes": nodes });
    // The walkthrough may be closed by now; nothing else to tell.
    let _ = host
        .request::<_, Value>(methods::UI_FLOW_UPDATE, &update)
        .await;
}

#[cfg(test)]
#[path = "review_mutants_tests.rs"]
mod tests;
