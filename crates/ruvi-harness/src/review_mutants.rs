//! Mutation testing from the review map (`docs/reviewer-design.md` §3): its
//! key "Test the tests" runs `review/mutants` and adds what each broken
//! function showed to that function's node.
//!
//! It runs in the background: each function costs a build.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::daemon::DaemonClient;
use ruvi_harnessd::walkthrough::{MUTATE_ACTION_ID, MUTATE_HINT, SUMMARY_NODE_ID};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::chat::Target;
use crate::review_stop::{new_run, stop};
use crate::review_words::with_fact;
use ruvi_plugin_sdk::protocol::methods;

/// Daemon method that runs the mutants.
const REVIEW_MUTANTS: &str = "review/mutants";
/// What the bar says of the key while the daemon works.
const RUNNING_HINT: &str = "testing the tests…";
/// The same after a run that broke no function, whose reason is on the
/// map's first box.
const NOTHING_HINT: &str = "test the tests (nothing ran: see the first box)";
/// What the box of a function says after a run, and its style.
const UNNOTICED: (&str, &str) = (" · no test notices", "risk");
const PROTECTED: (&str, &str) = (" · tests protect it", "ok");
/// Filter tag of risk nodes.
const RISK_TAG: &str = "risk";

/// What one review's mutation run needs.
#[derive(Clone)]
struct Mutable {
    target: Target,
    base: String,
    head: String,
    /// The walkthrough's nodes by id, without the results of a run.
    nodes: HashMap<String, Value>,
    /// The action of the map that runs it, with what the bar says of it now.
    action: Value,
    /// What else the map offers.
    other: Option<Value>,
    /// The run that is going.
    running: Option<String>,
    /// What the last run answered.
    answer: Option<Value>,
}

/// The open walkthroughs that can run mutation testing, by flow id.
#[derive(Clone, Default)]
pub(crate) struct Mutations(Arc<Mutex<HashMap<String, Mutable>>>);

impl Mutations {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Mutable>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Remembers the walkthrough `opened` with id `flow`, when its map can
    /// run mutation testing.
    pub fn opened(
        &self,
        flow: &Value,
        target: &Target,
        (base, head): (&str, &str),
        opened: &Value,
    ) {
        let mut actions = opened["actions"].as_array().into_iter().flatten();
        let Some(action) = actions.find(|a| a["id"] == MUTATE_ACTION_ID) else {
            return;
        };
        let nodes = opened["nodes"].as_array().into_iter().flatten();
        let mutable = Mutable {
            target: target.clone(),
            base: base.to_owned(),
            head: head.to_owned(),
            nodes: nodes.filter_map(by_id).collect(),
            action: action.clone(),
            other: None,
            running: None,
            answer: None,
        };
        self.lock().insert(flow.to_string(), mutable);
    }

    /// The walkthrough `flow` is about to show `nodes`. Returns them with
    /// what the last run found.
    pub fn changed(&self, flow: &Value, nodes: Vec<Value>) -> Vec<Value> {
        let mut open = self.lock();
        let Some(open) = open.get_mut(&flow.to_string()) else {
            return nodes;
        };
        open.nodes.extend(nodes.iter().filter_map(by_id));
        let found = open.found();
        let with_result = |node: Value| {
            let same = found.iter().find(|n| n["id"] == node["id"]);
            same.cloned().unwrap_or(node)
        };
        nodes.into_iter().map(with_result).collect()
    }

    /// Everything the map `flow` offers once it also offers `other`, or
    /// nothing else: an update replaces all the actions of a map.
    pub fn offering(&self, flow: &Value, mut other: Option<Value>) -> Value {
        if let Some(other) = &mut other {
            let label = other["label"].as_str().unwrap_or_default();
            other["hint"] = json!(label.to_lowercase());
        }
        match self.lock().get_mut(&flow.to_string()) {
            Some(open) => {
                open.other = other;
                open.actions()
            }
            None => json!(other.into_iter().collect::<Vec<_>>()),
        }
    }

    /// `ui/flow/closed`: a run has nowhere to show its results then.
    pub fn closed(&self, params: &Value) {
        let closed = self.lock().remove(&params["flow"].to_string());
        if let Some((mutable, run)) = closed.and_then(|m| m.running.clone().map(|run| (m, run))) {
            stop(&mutable.target, &run);
        }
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
            if mutable.running.is_some() {
                return;
            }
            mutable.running = Some(new_run());
            mutable.action["hint"] = json!(RUNNING_HINT);
            mutable.clone()
        };
        let (mutations, host) = (self.clone(), host.clone());
        tokio::spawn(async move {
            mutations.run(&host, flow, mutable).await;
        });
    }

    async fn run(&self, host: &Host, flow: Value, mutable: Mutable) {
        let running = json!({ "flow": flow, "actions": mutable.actions() });
        update(host, &running).await;
        let socket = mutable.target.socket.clone();
        let params = json!({
            "repoPath": mutable.target.project_root,
            "id": mutable.target.id,
            "base": mutable.base,
            "head": mutable.head,
            "run": mutable.running,
        });
        let answer = tokio::task::spawn_blocking(move || {
            DaemonClient::new(socket).call(REVIEW_MUTANTS, &params)
        })
        .await
        .map_err(|err| err.to_string())
        .and_then(|answer| answer.map_err(|err| format!("mutation testing did not run: {err}")));
        let answer = answer.unwrap_or_else(|why| json!({ "errors": [why] }));
        if let Some(ended) = self.ended(&flow, answer) {
            update(host, &ended).await;
        }
    }

    /// The update that shows `answer` on the walkthrough `flow`; none when it
    /// was closed.
    fn ended(&self, flow: &Value, answer: Value) -> Option<Value> {
        let mut open = self.lock();
        let open = open.get_mut(&flow.to_string())?;
        // A node that the run before said something of loses it.
        let mut nodes: HashMap<_, _> = open.found().iter().filter_map(by_id).collect();
        for (id, node) in &mut nodes {
            open.nodes[id].clone_into(node);
        }
        open.running = None;
        let broke_any = answer["results"].as_array().is_some_and(|r| !r.is_empty());
        open.answer = Some(answer);
        nodes.extend(open.found().iter().filter_map(by_id));
        let hint = if broke_any { MUTATE_HINT } else { NOTHING_HINT };
        open.action["hint"] = json!(hint);
        Some(json!({
            "flow": flow,
            "upsertNodes": nodes.into_values().collect::<Vec<_>>(),
            "actions": open.actions(),
        }))
    }
}

fn by_id(node: &Value) -> Option<(String, Value)> {
    Some((node["id"].as_str()?.to_owned(), node.clone()))
}

impl Mutable {
    fn actions(&self) -> Value {
        let actions = std::iter::once(&self.action).chain(&self.other);
        json!(actions.collect::<Vec<_>>())
    }

    /// The nodes that the last run says something of, with it: each function
    /// it broke, and the first box, which has the summary and any errors.
    fn found(&self) -> Vec<Value> {
        let Some(answer) = &self.answer else {
            return Vec::new();
        };
        let results = answer["results"].as_array().into_iter().flatten();
        let functions = results.filter_map(|result| {
            let node = self.nodes.get(result["node"].as_str()?)?;
            Some(with_result(node.clone(), result))
        });
        let lines: Vec<&str> = std::iter::once(&answer["summary"])
            .chain(answer["errors"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect();
        let first = self.nodes.get(SUMMARY_NODE_ID).cloned();
        let first = first.map(|node| with_body(node, &lines.join(" ")));
        functions.chain(first).collect()
    }
}

fn with_body(mut node: Value, fact: &str) -> Value {
    let body = with_fact(node["body"].as_str().unwrap_or_default(), fact);
    node["body"] = json!(body);
    node
}

/// The node of a function with the `result` of breaking it.
fn with_result(node: Value, result: &Value) -> Value {
    let mut node = with_body(node, result["sentence"].as_str().unwrap_or_default());
    let said = match (&result["risk"], &result["caught"]) {
        (Value::Bool(true), _) => Some(UNNOTICED),
        (_, Value::Bool(true)) => Some(PROTECTED),
        _ => None,
    };
    if let (Some((text, style)), Some(line)) = (said, node["card"]["lines"][0].as_array_mut()) {
        line.push(json!({ "text": text, "style": style }));
    }
    if result["risk"] == true {
        node["kind"] = json!("risk");
        if let Some(tags) = node["tags"].as_array_mut()
            && !tags.iter().any(|t| t == RISK_TAG)
        {
            tags.push(json!(RISK_TAG));
        }
    }
    node
}

async fn update(host: &Host, update: &Value) {
    // The walkthrough may be closed by now; nothing else to tell.
    let _ = host
        .request::<_, Value>(methods::UI_FLOW_UPDATE, update)
        .await;
}

#[cfg(test)]
#[path = "review_mutants_tests.rs"]
mod tests;
