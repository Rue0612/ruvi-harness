//! An open review joined again with the user's files, after they changed
//! (`docs/collective-design.md` §8, Ruvi's decision 0050).

use std::collections::BTreeSet;
use std::sync::Arc;

use ruvi_harnessd::proofs::GATES_NODE_ID;
use ruvi_harnessd::walkthrough::{MAX_NODE_BODY_CHARS, clip};
use ruvi_harnessd::worktrees::BRANCH_PREFIX;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use ruvi_plugin_sdk::protocol::{Level, STALE_VERSION, methods};

use crate::review::{Work, assemble_review, nodes_of, point_into};
use crate::review_heads::Agent;
use crate::review_proofs::OpenedReview;

/// How often a join starts over because the user was typing in the file.
const MAX_TRIES: usize = 3;
/// Id of the walkthrough node shown when rejoining a live review fails or holds
/// all proposed files.
pub(crate) const REJOIN_STALE_NODE_ID: &str = "rejoin-stale";
/// Id of the flow action that retries rejoining a stale review.
pub(crate) const REJOIN_ACTION_ID: &str = "rejoin";
/// Key bound to [`REJOIN_ACTION_ID`] on the stale-review node.
const REJOIN_KEY: &str = "r";
/// Filter tag of risk nodes.
const RISK_TAG: &str = "risk";

/// Outcome of rejoining an open review against the user's current files.
pub(crate) enum RejoinOutcome {
    /// The review was rejoined and updated in Ruvi.
    Updated(Box<OpenedReview>),
    /// Proposed edits did not change; the existing review is still current.
    Unchanged,
    /// Concurrent edits left no files eligible for `review/update`; Ruvi was
    /// updated with empty edits so the user can end the review cleanly.
    AllHeld(Box<OpenedReview>),
    /// Reading, joining, or updating the review failed.
    Failed(String),
}

/// Why an open review is stale and cannot run proofs until rejoined.
pub(crate) enum StaleReason {
    /// Concurrent edits left all files held on the agent branch.
    AllHeld,
    /// Reading, joining, or updating the review failed.
    Failed(String),
}

/// Joins the work of `opened` with the user's files as they are now, and
/// updates the review in Ruvi and in its chat.
pub(crate) async fn rejoin(host: &Host, opened: &OpenedReview) -> RejoinOutcome {
    let mut tries = 1;
    loop {
        let files = match assemble_review(host, &opened.work).await {
            Ok(files) => files,
            Err(err) => return RejoinOutcome::Failed(err),
        };
        if let Some(err) = files.join_failed {
            // Without the join the agent's changes would vanish from the tab.
            return RejoinOutcome::Failed(err);
        }
        let all_held = files.proposed.is_empty();
        if !all_held && files.proposed == opened.files.proposed {
            return RejoinOutcome::Unchanged;
        }
        if all_held && opened.files.waits && files.held.is_empty() {
            return RejoinOutcome::Unchanged;
        }
        if all_held && opened.files.proposed.is_empty() {
            return RejoinOutcome::AllHeld(Box::new(OpenedReview {
                files,
                ..opened.clone()
            }));
        }
        let changes = if all_held {
            // Ruvi can't show a review of no file, nor close one.
            nothing_in(&opened.work, opened.files.proposed_paths.iter())
        } else {
            files.proposed.clone()
        };
        let update = json!({
            "review": opened.review,
            "description": opened.work.summary(&files).unwrap_or_default(),
            "changes": changes,
        });
        match host
            .request::<_, Value>(methods::REVIEW_UPDATE, &update)
            .await
        {
            Ok(_) => {
                let joined = OpenedReview {
                    files,
                    ..opened.clone()
                };
                if all_held {
                    return RejoinOutcome::AllHeld(Box::new(joined));
                }
                let note = joined.work.note(joined.review, &joined.files);
                joined.outcomes.updated(joined.review, note);
                return RejoinOutcome::Updated(Box::new(joined));
            }
            Err(err) if err.code == STALE_VERSION && tries < MAX_TRIES => tries += 1,
            Err(err) => return RejoinOutcome::Failed(err.message),
        }
    }
}

/// Changes that propose nothing for each of `paths` in the review of `work`:
/// its description says why, and the user can end it.
pub(crate) fn nothing_in<'a>(work: &Work, paths: impl Iterator<Item = &'a String>) -> Vec<Value> {
    let root = &work.target.project_root;
    paths
        .map(|path| json!({ "path": root.join(path), "edits": [] }))
        .collect()
}

/// Walkthrough risk node shown when rejoining `opened` fails or holds all files.
pub(crate) fn stale_node(opened: &OpenedReview, reason: &StaleReason) -> Value {
    let branch = format!("{BRANCH_PREFIX}{}", opened.work.target.id);
    let (title, body) = match reason {
        StaleReason::Failed(err) => (
            "Review stale: rejoin failed",
            format!(
                "Could not rejoin this review with current files: {err}. \
                 Proofs are paused until rejoin succeeds. Press {REJOIN_KEY} to rejoin."
            ),
        ),
        StaleReason::AllHeld => {
            let held: Vec<String> = opened
                .files
                .held
                .iter()
                .map(|(path, why)| format!("{path} ({why})"))
                .collect();
            let detail = if held.is_empty() {
                format!("All proposed files are now held on {branch} for git merge.")
            } else {
                format!(
                    "All proposed files are now held on {branch} for git merge: {}.",
                    held.join(", ")
                )
            };
            (
                "Review stale: all files held",
                format!("{detail} Proofs are paused. Press {REJOIN_KEY} to rejoin."),
            )
        }
    };
    json!({
        "id": REJOIN_STALE_NODE_ID,
        "title": title,
        "body": clip(&body, MAX_NODE_BODY_CHARS),
        "kind": "risk",
        "target": { "kind": "none" },
        "tags": [RISK_TAG],
        "actions": [{ "id": REJOIN_ACTION_ID, "label": "Rejoin", "key": REJOIN_KEY }],
    })
}

/// Updated chat review block text when rejoining `opened` fails or holds all files.
pub(crate) fn stale_chat_note(opened: &OpenedReview, reason: &StaleReason) -> String {
    let branch = format!("{BRANCH_PREFIX}{}", opened.work.target.id);
    match reason {
        StaleReason::Failed(err) => {
            format!("Review {} · stale (rejoin failed: {err})", opened.review)
        }
        StaleReason::AllHeld => match opened.work.summary(&opened.files) {
            Some(summary) => format!(
                "Review {} · stale (all files held)\n{summary}",
                opened.review
            ),
            None => format!(
                "Review {} · stale (all files held on {branch})",
                opened.review
            ),
        },
    }
}

/// Warning shown via `ui/notify` when `opened` becomes stale while its map is closed.
pub(crate) fn stale_warning(opened: &OpenedReview, reason: &StaleReason) -> String {
    let branch = format!("{BRANCH_PREFIX}{}", opened.work.target.id);
    match reason {
        StaleReason::Failed(err) => {
            format!("review {} is stale: rejoin failed ({err})", opened.review)
        }
        StaleReason::AllHeld => format!(
            "review {} is stale: all proposed files are now held on {branch}",
            opened.review
        ),
    }
}

/// Sends a `ui/flow/update` patch to `flow`, ignoring errors if it was closed.
pub(crate) async fn flow_update(host: &Host, flow: &Value, change: &Value) {
    let mut params = change.clone();
    params["flow"] = flow.clone();
    // The walkthrough may be closed by now; nothing else to tell.
    let _ = host
        .request::<_, Value>(methods::UI_FLOW_UPDATE, &params)
        .await;
}

/// Restores the chat review block and removes the stale node once rejoined.
pub(crate) async fn clear_stale_ui(host: &Host, opened: &OpenedReview, flow: Option<&Value>) {
    let note = opened.work.note(opened.review, &opened.files);
    opened.outcomes.updated(opened.review, note);
    if let Some(flow) = flow {
        flow_update(
            host,
            flow,
            &json!({ "removeNodes": [REJOIN_STALE_NODE_ID] }),
        )
        .await;
    }
}

/// Applies `change` to `opened` and returns non-proof nodes that changed.
pub(crate) fn apply_opened_change(
    opened: &mut Arc<OpenedReview>,
    shown: &BTreeSet<String>,
    change: impl FnOnce(&mut OpenedReview),
) -> Vec<Value> {
    let before = opened.nodes.clone();
    let opened = Arc::make_mut(opened);
    change(opened);
    let raw_nodes = std::mem::take(&mut opened.raw_nodes);
    let mut nodes = changed_nodes(opened, raw_nodes, &before);
    nodes.retain(|n| !n["id"].as_str().is_some_and(|id| shown.contains(id)));
    nodes
}

/// Builds a `ui/flow/update` patch for changed nodes and optional stale-node removal.
pub(crate) fn nodes_patch(
    opened: &OpenedReview,
    flow: &Value,
    nodes: Vec<Value>,
    was_stale: bool,
) -> Option<Value> {
    if nodes.is_empty() && !was_stale {
        return None;
    }
    let mut patch = json!({});
    if !nodes.is_empty() {
        patch["upsertNodes"] = json!(opened.mutations.changed(flow, nodes));
    }
    if was_stale {
        patch["removeNodes"] = json!([REJOIN_STALE_NODE_ID]);
    }
    Some(patch)
}

/// Surfaces a stale review in the chat block and on the map (or via notify).
pub(crate) async fn show_stale(
    host: &Host,
    opened: &OpenedReview,
    flow: Option<&Value>,
    mut nodes: Vec<Value>,
    reason: &StaleReason,
) {
    opened
        .outcomes
        .updated(opened.review, stale_chat_note(opened, reason));
    if let Some(flow) = flow {
        nodes = opened.mutations.changed(flow, nodes);
        nodes.push(stale_node(opened, reason));
        flow_update(host, flow, &json!({ "upsertNodes": nodes })).await;
    } else {
        let msg = stale_warning(opened, reason);
        crate::plugin::show(host, true, Level::Warn, msg).await;
    }
}

/// Replaces `now` with `joined` while keeping `now.raw_nodes`.
pub(crate) fn replace_opened(now: &mut OpenedReview, joined: OpenedReview) {
    let raw_nodes = std::mem::take(&mut now.raw_nodes);
    *now = joined;
    now.raw_nodes = raw_nodes;
}

/// Points `raw_nodes`, as the daemon sent them, into `joined`, and returns
/// the ones that differ from `before`.
pub(crate) fn changed_nodes(
    joined: &mut OpenedReview,
    raw_nodes: Vec<Value>,
    before: &[Value],
) -> Vec<Value> {
    let mut flow = json!({ "nodes": raw_nodes });
    point_into(&mut flow, &json!(joined.review), &joined.files);
    let nodes = nodes_of(&flow);
    let changed = nodes.iter().filter(|node| !before.contains(node));
    let changed = changed.cloned().collect();
    (joined.raw_nodes, joined.nodes) = (raw_nodes, nodes);
    changed
}

/// Updates `shown` with the ids of `nodes` and returns the ids of nodes that
/// were shown before and are no longer present.
pub(crate) fn update_shown(shown: &mut BTreeSet<String>, nodes: &[Value]) -> BTreeSet<String> {
    let now: BTreeSet<String> = nodes
        .iter()
        .filter_map(|node| node["id"].as_str().map(str::to_owned))
        .collect();
    // The box that said "testing again" takes the place of the checks.
    let mut before = std::mem::replace(shown, now.clone());
    if !before.is_empty() {
        before.insert(GATES_NODE_ID.to_owned());
    }
    before.difference(&now).cloned().collect()
}

/// `agent` with its project's folder without symbolic links.
pub(crate) fn resolve((root, id): Agent) -> Agent {
    (root.canonicalize().unwrap_or(root), id)
}
