//! The map of a turn that proposes nothing: each file that stays with the
//! agent, and why.

use std::collections::BTreeSet;

use ruvi_harnessd::hidden_chars::show_hidden;
use ruvi_harnessd::walkthrough::{
    FLOW_TITLE, MAX_NODE_BODY_CHARS, MAX_NODE_TITLE_CHARS, SUMMARY_NODE_ID, clip,
};
use serde_json::{Value, json};

use crate::review_wire::{Review, Skipped, worktree};

/// Kind, tag and filter of the nodes here.
const RISK: &str = "risk";
/// Starts the id of the node of a held file.
const HELD_ID: &str = "held:";

/// The `ui/flow/open` of a turn on `branch` whose files were all held or
/// skipped. A node of `walkthrough` that pointed into the review says why it
/// isn't there, and the files without a node get one.
pub(crate) fn held_walkthrough(
    walkthrough: Option<Value>,
    branch: &str,
    review: &Review,
    skipped: &Skipped,
) -> Value {
    let place = worktree(branch);
    let mut flow = walkthrough.unwrap_or_else(|| only_summary(&place, review, skipped));
    if let Some(nodes) = flow["nodes"].as_array_mut() {
        let covered = tell_why(nodes, review, &place);
        let left = review
            .held
            .iter()
            .filter(|(path, _)| !covered.contains(path));
        nodes.extend(left.map(|(path, why)| {
            let id = format!("{HELD_ID}{path}");
            risk_node(&id, &show_hidden(path), &not_in_review(why, &place))
        }));
        if skipped.total() > 0 {
            let body = format!(
                "{} entries git does not review here (symlinks, submodules, unsafe paths). \
                 They are in {place}.",
                skipped.total()
            );
            nodes.push(risk_node("skipped", "Skipped entries", &body));
        }
    }
    if flow.get("mode").is_none() {
        flow["mode"] = json!("map");
    }
    flow
}

/// Turns the `nodes` that point into the review into risks that say why
/// their file isn't there. Returns those files.
fn tell_why(nodes: &mut [Value], review: &Review, place: &str) -> BTreeSet<String> {
    let mut covered = BTreeSet::new();
    for node in nodes {
        if node["target"]["kind"] != "review" {
            continue;
        }
        let file = node["target"]["file"].as_str().unwrap_or_default();
        let mut out = review.held.iter().chain(&review.gone);
        let why = out.find(|(path, _)| path == file);
        let why = why.map_or("not proposed", |(_, why)| why.as_str());
        let before = node["body"].as_str().unwrap_or_default();
        let body = format!("{before} {}", not_in_review(why, place));
        covered.insert(file.to_owned());
        node["body"] = json!(clip(body.trim_start(), MAX_NODE_BODY_CHARS));
        node["kind"] = json!(RISK);
        node["target"] = json!({ "kind": "none" });
        tag_as_risk(node);
    }
    covered
}

fn not_in_review(why: &str, place: &str) -> String {
    format!("Not in the review: {why}. Copy it by hand from {place}.")
}

fn risk_node(id: &str, title: &str, body: &str) -> Value {
    json!({
        "id": id,
        "title": clip(title, MAX_NODE_TITLE_CHARS),
        "body": clip(body, MAX_NODE_BODY_CHARS),
        "kind": RISK,
        "target": { "kind": "none" },
        "tags": [RISK],
    })
}

/// The map when the daemon made none.
fn only_summary(place: &str, review: &Review, skipped: &Skipped) -> Value {
    let total = review.held.len() + skipped.total();
    let noun = if total == 1 { "change" } else { "changes" };
    let body = format!("{total} {noun} could not be proposed in a review and stayed in {place}.");
    json!({
        "title": FLOW_TITLE,
        "nodes": [risk_node(SUMMARY_NODE_ID, FLOW_TITLE, &body)],
        "edges": [],
        "active": SUMMARY_NODE_ID,
        "filters": [{ "id": RISK, "label": "Risks", "style": RISK }],
    })
}

fn tag_as_risk(node: &mut Value) {
    match node["tags"].as_array_mut() {
        Some(tags) if tags.iter().any(|tag| tag == RISK) => {}
        Some(tags) => tags.push(json!(RISK)),
        None => node["tags"] = json!([RISK]),
    }
}
