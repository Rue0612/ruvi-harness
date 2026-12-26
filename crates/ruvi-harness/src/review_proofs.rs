//! Red→Green test proofs and the three gates, added to an open review
//! walkthrough once the daemon has run them (`docs/test-proofs-design.md`;
//! 2026-12-21: shown in the review map, run when the review opens).
//!
//! The first run builds the workspace from nothing and can take minutes, so
//! it runs in the background and never holds the editor or the chat.

use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::proofs::PROOFS_TAG;
use ruvi_harnessd::walkthrough::{MAX_NODE_BODY_CHARS, clip};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::chat::Target;
use crate::protocol::methods;
use crate::review::{Review, point_into};
use crate::review_accepted::Accepted;

/// Daemon method that runs the proofs.
const REVIEW_PROOFS: &str = "review/proofs";
/// Id of the node that says why proofs could not run or what failed.
pub(crate) const PROOF_PROBLEMS_NODE_ID: &str = "proof-problems";
/// Title of that node.
const PROOF_PROBLEMS_TITLE: &str = "Proofs: problems";

/// What the plugin needs to add proofs to one opened review.
pub(crate) struct OpenedReview {
    /// The agent and its daemon.
    pub target: Target,
    /// `base` and `head` of `review/prepare`.
    pub base: String,
    pub head: String,
    /// The walkthrough flow id that `ui/flow/open` answered.
    pub flow: Value,
    /// The review id that `review/propose` answered.
    pub review: Value,
    /// Which files the review proposed and which it held.
    pub files: Review,
    /// The buffers whose accepted code is not saved.
    pub accepted: Accepted,
}

/// Runs the proofs of `opened` and adds their nodes to its walkthrough.
pub(crate) async fn add_proofs(host: Host, opened: OpenedReview) {
    let (nodes, groups) = match run(&host, &opened).await {
        Ok(answer) => answer,
        Err(why) => (vec![problems_node(&[why])], Vec::new()),
    };
    let mut flow = json!({ "nodes": nodes });
    point_into(&mut flow, &opened.review, &opened.files);
    let mut update = json!({ "flow": opened.flow, "upsertNodes": flow["nodes"] });
    if !groups.is_empty() {
        // Ruvi counts and colors the tests group from its nodes.
        update["groups"] = json!(groups);
    }
    // The walkthrough may be closed by now; nothing else to tell.
    let _ = host
        .request::<_, Value>(methods::UI_FLOW_UPDATE, &update)
        .await;
}

/// The nodes `review/proofs` answered, plus one for its errors, if any, and
/// the group counts it asks Ruvi for.
async fn run(host: &Host, opened: &OpenedReview) -> Result<(Vec<Value>, Vec<Value>), String> {
    let open = opened
        .accepted
        .unsaved(host, &opened.target.project_root)
        .await
        .map_err(|err| format!("proofs did not run: {err}"))?;
    let socket = opened.target.socket.clone();
    let params = json!({
        "repoPath": opened.target.project_root,
        "id": opened.target.id,
        "base": opened.base,
        "head": opened.head,
        "open": open,
    });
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

/// One node listing why proofs or gates could not run.
pub(crate) fn problems_node(lines: &[String]) -> Value {
    json!({
        "id": PROOF_PROBLEMS_NODE_ID,
        "title": PROOF_PROBLEMS_TITLE,
        "body": clip(&lines.join(" "), MAX_NODE_BODY_CHARS),
        "kind": "explain",
        "target": { "kind": "none" },
        "tags": [PROOFS_TAG],
    })
}

#[cfg(test)]
#[path = "review_proofs_tests.rs"]
mod tests;
