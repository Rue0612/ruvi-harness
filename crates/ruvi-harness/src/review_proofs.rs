//! Red→Green test proofs and the three gates, added to an open review
//! walkthrough once the daemon has run them (`docs/test-proofs-design.md`;
//! 2026-12-21: shown in the review map, run when the review opens).
//!
//! The first run builds the workspace from nothing and can take minutes, so
//! it runs in the background and never holds the editor or the chat.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::daemon::DaemonClient;
use ruvi_harnessd::hidden_chars::show_hidden_lines;
use ruvi_harnessd::proofs::{GATES_NODE_ID, PROOFS_TAG};
use ruvi_harnessd::walkthrough::{MAX_NODE_BODY_CHARS, clip};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::outcome::Outcomes;
use crate::review::{Review, Work};
use crate::review_accepted::Accepted;
use crate::review_checks::Checks;
use crate::review_points::point_into;
use crate::review_pull_text::Pull;

/// Daemon method that runs the proofs.
const REVIEW_PROOFS: &str = "review/proofs";
/// Id of the node that says why proofs could not run or what failed.
pub(crate) const PROOF_PROBLEMS_NODE_ID: &str = "proof-problems";
/// Title of that node.
const PROOF_PROBLEMS_TITLE: &str = "Proofs: problems";
/// Id of the flow action that retries running proofs for the review.
pub(crate) const PROOF_RETRY_ACTION_ID: &str = "proof-retry";
/// Key bound to [`PROOF_RETRY_ACTION_ID`] on the proof-problems node.
const PROOF_RETRY_KEY: &str = "r";
/// Filter tag of risk nodes.
const RISK_TAG: &str = "risk";
/// The checks' box while the tests run again.
pub(crate) const AGAIN_TITLE: &str = "Testing again";
const AGAIN_BODY: &str =
    "The code this review joins changed. The test results on this map are from before that.";

/// What the plugin needs to test an open review and to update it.
#[derive(Clone)]
pub(crate) struct OpenedReview {
    pub work: Arc<Work>,
    /// The review id that `review/propose` answered.
    pub review: u64,
    /// What it proposes and what it held.
    pub files: Review,
    /// The nodes of its walkthrough as the daemon sent them, which point to
    /// no review.
    pub raw_nodes: Vec<Value>,
    /// The same, pointed at this review.
    pub nodes: Vec<Value>,
    /// The buffers whose accepted code is not saved.
    pub accepted: Accepted,
    /// Its block in the chat.
    pub outcomes: Outcomes,
    /// The maps that can test their tests.
    pub checks: Checks,
    /// Its pull request.
    pub pull: Pull,
}

/// Runs the proofs of `opened` as `run`: the nodes to add to its walkthrough, and the
/// counts of their groups.
pub(crate) async fn prove(
    host: &Host,
    opened: &OpenedReview,
    run: &str,
) -> (Vec<Value>, Vec<Value>) {
    let (nodes, groups) = match ask(host, opened, run).await {
        Ok(answer) => answer,
        Err(why) => (vec![problems_node(&[why])], Vec::new()),
    };
    let mut flow = json!({ "nodes": nodes });
    point_into(&mut flow, &json!(opened.review), &opened.files);
    let nodes = flow["nodes"].as_array_mut().map(std::mem::take);
    (nodes.unwrap_or_default(), groups)
}

/// What `review/proofs` needs to test `opened` on the files as they are now.
pub(crate) async fn asks(host: &Host, opened: &OpenedReview) -> Result<Value, String> {
    let work = &opened.work;
    let root = &work.target.project_root;
    let open = opened.accepted.unsaved(host, root).await?;
    Ok(json!({
        "repoPath": root,
        "id": work.target.id,
        "base": work.base,
        "head": work.head,
        "open": open,
    }))
}

/// The nodes `review/proofs` answered, plus one for its errors, if any, and
/// the group counts it asks Ruvi for.
async fn ask(
    host: &Host,
    opened: &OpenedReview,
    run: &str,
) -> Result<(Vec<Value>, Vec<Value>), String> {
    let mut params = asks(host, opened)
        .await
        .map_err(|err| format!("proofs did not run: {err}"))?;
    params["run"] = json!(run);
    let socket = opened.work.target.socket.clone();
    let answer =
        tokio::task::spawn_blocking(move || DaemonClient::new(socket).call(REVIEW_PROOFS, &params))
            .await
            .map_err(|err| err.to_string())?
            .map_err(|err| format!("proofs did not run: {err}"))?;
    let mut nodes: Vec<Value> = answer["nodes"].as_array().cloned().unwrap_or_default();
    let errors: Vec<String> = answer["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e.as_str().map(str::to_owned))
        .collect();
    if !errors.is_empty() {
        nodes.push(problems_node(&errors));
    }
    let groups = answer["groups"].as_array().cloned().unwrap_or_default();
    Ok((nodes, groups))
}

/// One node listing why proofs or gates could not run, with an action that
/// runs them again. A reason can name a test, which the agent chose, so
/// every hidden character in it is shown.
pub(crate) fn problems_node(lines: &[String]) -> Value {
    let mut told = BTreeSet::new();
    let lines = lines.iter().map(String::as_str);
    let lines: Vec<&str> = lines.filter(|line| told.insert(*line)).collect();
    let lines = show_hidden_lines(&lines.join("\n"));
    json!({
        "id": PROOF_PROBLEMS_NODE_ID,
        "title": PROOF_PROBLEMS_TITLE,
        "body": clip(&lines, MAX_NODE_BODY_CHARS),
        "kind": "risk",
        "target": { "kind": "none" },
        "tags": [PROOFS_TAG, RISK_TAG],
        "actions": [retry()],
    })
}

/// What runs the proofs again. Ruvi offers a node's own actions beside the
/// code only, so the whole map offers it too.
fn retry() -> Value {
    json!({ "id": PROOF_RETRY_ACTION_ID, "label": "Retry the proofs", "key": PROOF_RETRY_KEY })
}

/// The `ui/flow/update` of `flow` that shows `nodes` and takes `gone` off the map. A
/// test that the walkthrough had before any proof goes back to how it was.
pub(crate) fn proof_change(
    opened: &OpenedReview,
    flow: &Value,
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
    let failed = nodes
        .iter()
        .any(|node| node["id"] == PROOF_PROBLEMS_NODE_ID);
    let actions = opened.checks.offering(flow, failed.then(retry));
    let mut change = json!({ "upsertNodes": nodes, "actions": actions });
    if !remove.is_empty() {
        change["removeNodes"] = json!(remove);
    }
    if again || !groups.is_empty() {
        // Ruvi counts and colors the tests group from its nodes.
        change["groups"] = json!(groups);
    }
    change
}

/// The placeholder node shown while proofs re-run after an accepted change.
pub(crate) fn again_node() -> Value {
    json!({
        "id": GATES_NODE_ID,
        "title": AGAIN_TITLE,
        "body": AGAIN_BODY,
        "kind": "explain",
        "target": { "kind": "none" },
        "tags": [PROOFS_TAG],
    })
}

#[cfg(test)]
#[path = "review_proofs_tests.rs"]
mod tests;
