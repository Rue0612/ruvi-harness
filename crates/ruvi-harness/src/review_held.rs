//! Held-only walkthrough construction when a turn has no proposed files
//! (`review.proposed.is_empty()`) but still has held or skipped changes on the
//! agent branch.

use std::collections::BTreeSet;

use ruvi_harnessd::walkthrough::{
    FLOW_TITLE, MAX_NODE_BODY_CHARS, MAX_NODE_TITLE_CHARS, SUMMARY_NODE_ID, clip,
};
use ruvi_harnessd::worktrees::BRANCH_PREFIX;
use ruvi_plugin_sdk::protocol::methods;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::chat::Target;
use crate::review::{Reviews, Work};
use crate::review_wire::{Review, Skipped};

/// Opens a held-only walkthrough when nothing could be proposed and marks the
/// turn reviewed.
pub(crate) async fn finish_held_only(
    host: &Host,
    target: &Target,
    reviews: &Reviews,
    work: &Work,
    review: &Review,
    walkthrough: Option<Value>,
) -> Option<String> {
    let summary = work.summary(review);
    let notice = if !review.held.is_empty() || work.plan.skipped.total() > 0 {
        let branch = format!("{BRANCH_PREFIX}{}", target.id);
        let flow = held_walkthrough(walkthrough, &branch, review, &work.plan.skipped);
        match host.request::<_, Value>(methods::UI_FLOW_OPEN, &flow).await {
            Ok(_) => summary,
            Err(err) => Some(match summary {
                Some(text) => format!("{text}\nno walkthrough: {}", err.message),
                None => format!("no walkthrough: {}", err.message),
            }),
        }
    } else {
        summary
    };
    reviews.reviewed(target, work.head.clone()).await;
    notice
}

/// Builds `ui/flow/open` parameters for a turn whose files were all held or
/// skipped (no `review/propose` tab opened). Every held or deleted file is
/// shown as a `risk` node with its reason and `git merge` guidance.
pub(crate) fn held_walkthrough(
    walkthrough: Option<Value>,
    branch: &str,
    review: &Review,
    skipped: &Skipped,
) -> Value {
    let mut flow = walkthrough.unwrap_or_else(|| {
        let body = held_summary_body(branch, review, skipped);
        json!({
            "title": FLOW_TITLE,
            "nodes": [{
                "id": SUMMARY_NODE_ID,
                "title": FLOW_TITLE,
                "body": clip(&body, MAX_NODE_BODY_CHARS),
                "kind": "risk",
                "target": { "kind": "none" },
                "tags": ["risk"],
            }],
            "edges": [],
            "active": SUMMARY_NODE_ID,
            "filters": [{ "id": "risk", "label": "Risks", "style": "risk" }],
        })
    });
    let mut covered = BTreeSet::new();
    if let Some(nodes) = flow["nodes"].as_array_mut() {
        for node in nodes.iter_mut() {
            if node["target"]["kind"] == "review" {
                let file = node["target"]["file"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                covered.insert(file.clone());
                let why = review
                    .held
                    .iter()
                    .chain(&review.gone)
                    .find(|(path, _)| *path == file)
                    .map_or("not proposed", |(_, why)| why.as_str());
                let body = node["body"].as_str().unwrap_or_default();
                let body = format!(
                    "{body} Not in the review: {why}. Left on {branch} for git merge {branch}."
                );
                node["body"] = json!(clip(body.trim_start(), MAX_NODE_BODY_CHARS));
                node["kind"] = json!("risk");
                node["target"] = json!({ "kind": "none" });
                push_risk_tag(node);
            }
        }
        for (path, why) in &review.held {
            if covered.contains(path) {
                continue;
            }
            let body =
                format!("Not in the review: {why}. Left on {branch} for git merge {branch}.");
            nodes.push(json!({
                "id": format!("held:{path}"),
                "title": clip(path, MAX_NODE_TITLE_CHARS),
                "body": clip(&body, MAX_NODE_BODY_CHARS),
                "kind": "risk",
                "target": { "kind": "none" },
                "tags": ["risk"],
            }));
        }
        if skipped.total() > 0 {
            let body = format!(
                "{} entries git does not review here (symlinks, submodules, unsafe paths). \
                 Left on {branch} for git merge {branch}.",
                skipped.total()
            );
            nodes.push(json!({
                "id": "held:skipped",
                "title": "Skipped entries",
                "body": clip(&body, MAX_NODE_BODY_CHARS),
                "kind": "risk",
                "target": { "kind": "none" },
                "tags": ["risk"],
            }));
        }
    }
    if flow.get("mode").is_none() {
        flow["mode"] = json!("map");
    }
    flow
}

fn held_summary_body(branch: &str, review: &Review, skipped: &Skipped) -> String {
    let total = review.held.len() + skipped.total();
    let noun = if total == 1 { "change" } else { "changes" };
    format!(
        "{total} {noun} could not be proposed in a review tab and stayed on {branch}. \
         Inspect each risk node below and run `git merge {branch}` when ready."
    )
}

fn push_risk_tag(node: &mut Value) {
    let has_risk = node["tags"]
        .as_array()
        .is_some_and(|tags| tags.iter().any(|tag| tag == "risk"));
    if !has_risk {
        if let Some(tags) = node["tags"].as_array_mut() {
            tags.push(json!("risk"));
        } else {
            node["tags"] = json!(["risk"]);
        }
    }
}
