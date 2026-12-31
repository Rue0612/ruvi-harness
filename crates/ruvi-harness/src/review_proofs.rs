//! Red→Green test proofs and the three gates, added to an open review
//! walkthrough once the daemon has run them (`docs/test-proofs-design.md`;
//! 2026-12-21: shown in the review map, run when the review opens).
//!
//! The first run builds the workspace from nothing and can take minutes, so
//! it runs in the background and never holds the editor or the chat.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::daemon::DaemonClient;
use ruvi_harnessd::proofs::{GATES_NODE_ID, PROOFS_TAG};
use ruvi_harnessd::walkthrough::{MAX_NODE_BODY_CHARS, clip};
use ruvi_plugin_sdk::protocol::{Level, Span, Style, View, ViewKind, ViewRef, methods};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::mode::span;
use crate::outcome::Outcomes;
use crate::review::{Review, Work, point_into};
use crate::review_accepted::Accepted;
use crate::review_mutants::Mutations;

/// Daemon method that runs the proofs.
const REVIEW_PROOFS: &str = "review/proofs";
/// Id of the node that says why proofs could not run or what failed.
pub(crate) const PROOF_PROBLEMS_NODE_ID: &str = "proof-problems";
/// Title of that node.
const PROOF_PROBLEMS_TITLE: &str = "Proofs: problems";
/// Id of the flow action that opens the full multi-line proof log window.
pub(crate) const PROOF_LOG_ACTION_ID: &str = "proof-log";
/// Id of the flow action that retries running proofs for the review.
pub(crate) const PROOF_RETRY_ACTION_ID: &str = "proof-retry";
/// Key bound to [`PROOF_LOG_ACTION_ID`] on the proof-problems node.
const PROOF_LOG_KEY: &str = "l";
/// Key bound to [`PROOF_RETRY_ACTION_ID`] on the proof-problems node.
const PROOF_RETRY_KEY: &str = "r";
/// Filter tag of risk nodes.
const RISK_TAG: &str = "risk";
/// The checks' box while the tests run again.
pub(crate) const AGAIN_TITLE: &str = "Testing again";
const AGAIN_BODY: &str =
    "The code this review joins changed. The test results on this map are from before that.";
/// Size of the proof log window, in percent of the screen.
const LOG_WIDTH: u8 = 80;
const LOG_HEIGHT: u8 = 70;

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
    pub mutations: Mutations,
}

/// Output of running proofs for one open review.
pub(crate) struct ProofResult {
    /// Nodes to upsert on the walkthrough map.
    pub nodes: Vec<Value>,
    /// Group counts for the walkthrough map.
    pub groups: Vec<Value>,
    /// Full, unclipped proof error entries for the scrollable log view.
    pub errors: Vec<String>,
}

/// Runs the proofs of `opened` as `run`: the nodes to add to its walkthrough,
/// the counts of their groups, and any full unclipped error entries.
pub(crate) async fn prove(host: &Host, opened: &OpenedReview, run: &str) -> ProofResult {
    let (nodes, groups, errors) = match ask(host, opened, run).await {
        Ok(answer) => answer,
        Err(why) => (
            vec![problems_node(std::slice::from_ref(&why))],
            Vec::new(),
            vec![why],
        ),
    };
    let mut flow = json!({ "nodes": nodes });
    point_into(&mut flow, &json!(opened.review), &opened.files);
    let nodes = flow["nodes"].as_array_mut().map(std::mem::take);
    ProofResult {
        nodes: nodes.unwrap_or_default(),
        groups,
        errors,
    }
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

/// The nodes `review/proofs` answered, plus one for its errors, if any, the
/// group counts it asks Ruvi for, and the unclipped errors.
async fn ask(
    host: &Host,
    opened: &OpenedReview,
    run: &str,
) -> Result<(Vec<Value>, Vec<Value>, Vec<String>), String> {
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
    Ok((nodes, groups, errors))
}

/// One risk node summarizing why proofs or gates failed, with actions to view
/// the full unclipped log and retry proofs.
pub(crate) fn problems_node(lines: &[String]) -> Value {
    let flat_lines: Vec<&str> = lines.iter().flat_map(|s| s.lines()).collect();
    let count = lines.len();
    let first = flat_lines
        .iter()
        .find(|line| !line.trim().is_empty())
        .copied()
        .unwrap_or_default()
        .trim();
    let summary = if count == 1 && flat_lines.len() <= 1 {
        format!(
            "1 proof error: {first}. Press {PROOF_LOG_KEY} to view log, {PROOF_RETRY_KEY} to retry."
        )
    } else {
        let noun = if count == 1 { "error" } else { "errors" };
        format!(
            "{count} proof {noun} ({} lines): {first}. Press {PROOF_LOG_KEY} to view log, {PROOF_RETRY_KEY} to retry.",
            flat_lines.len()
        )
    };
    json!({
        "id": PROOF_PROBLEMS_NODE_ID,
        "title": PROOF_PROBLEMS_TITLE,
        "body": clip(&summary, MAX_NODE_BODY_CHARS),
        "kind": "risk",
        "target": { "kind": "none" },
        "tags": [PROOFS_TAG, RISK_TAG],
        "actions": [
            { "id": PROOF_LOG_ACTION_ID, "label": "View log", "key": PROOF_LOG_KEY },
            { "id": PROOF_RETRY_ACTION_ID, "label": "Retry", "key": PROOF_RETRY_KEY },
        ],
    })
}

/// Formats full, unclipped proof error entries into styled lines for `ui/view/open`.
pub(crate) fn log_lines(errors: &[String]) -> Vec<Vec<Span>> {
    let mut out = Vec::new();
    for (idx, error) in errors.iter().enumerate() {
        if idx > 0 {
            out.push(vec![span("", Style::Normal)]);
        }
        for line in error.split('\n') {
            let trimmed = line.trim_start();
            let style = if trimmed.starts_with("error") {
                Style::Error
            } else if trimmed.starts_with("warning") {
                Style::Warn
            } else if trimmed.starts_with("-->") || trimmed.starts_with('|') {
                Style::Muted
            } else {
                Style::Normal
            };
            out.push(vec![span(line, style)]);
        }
    }
    out
}

/// Opens a scrollable floating TUI window showing the full unclipped proof error log.
pub(crate) async fn open_log_view(host: &Host, review: u64, errors: &[String]) {
    if errors.is_empty() {
        crate::plugin::show(
            host,
            true,
            Level::Info,
            "no proof errors recorded for this review".to_owned(),
        )
        .await;
        return;
    }
    let view = View {
        kind: ViewKind::Float,
        title: Some(format!("Proof log · Review {review}")),
        width: Some(LOG_WIDTH),
        height: Some(LOG_HEIGHT),
        list: false,
        cursor: None,
        selectable: None,
        field: None,
        copy: None,
        details: Vec::new(),
        lines: log_lines(errors),
        keys: Vec::new(),
    };
    if let Err(err) = host.request::<_, ViewRef>(methods::UI_OPEN, &view).await {
        crate::plugin::show(host, true, Level::Error, err.message).await;
    }
}

/// The `ui/flow/update` that shows `nodes` and takes `gone` off the map. A
/// test that the walkthrough had before any proof goes back to how it was.
pub(crate) fn proof_change(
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
