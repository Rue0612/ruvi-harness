//! The review after a chat turn (`docs/walkthrough-design.md` §2,
//! `docs/collective-design.md` §8).
//!
//! When the daemon's write policy is `review`, the end of a turn asks the
//! daemon for `review/prepare`: the agent's work since its last review. A
//! file whose user copy still matches the agent's base goes straight into
//! `review/propose`. Diverged files go through the daemon's confined 3-way
//! `review/join`; clean joins are proposed (with dual-edited Rust symbols
//! marked in the description and walkthrough), and conflicts stay on the
//! agent's branch for `git merge`. A file the agent deleted is proposed as a
//! deletion while the user's copy is the one the agent started from.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use crate::daemon::DaemonClient;
use ruvi_harness_sandbox::plain_file::read_small_text;
use ruvi_harnessd::join::MarkedSymbol;
use ruvi_harnessd::review::MAX_REVIEW_BYTES;
#[cfg(test)]
use ruvi_harnessd::review::text_sha256;
use ruvi_harnessd::walkthrough::{MAX_NODE_BODY_CHARS, clip, file_node_id, symbol_node_id};
use ruvi_harnessd::worktrees::BRANCH_PREFIX;
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde_json::{Value, json};

use crate::chat::Target;
use crate::review_delete::GOES;
pub use crate::review_heads::Reviews;
use crate::review_held::finish_held_only;
use crate::review_proofs::OpenedReview;
use crate::review_rejoin::nothing_in;
pub(crate) use crate::review_wire::{
    Change, Current, JoinFileResult, JoinResponse, OpenBuffer, Opened, Plan, Prepared, Review,
    needs_join,
};
#[cfg(test)]
pub(crate) use crate::review_wire::{LeftOut, PROPOSE_BUDGET_BYTES, Skipped, end_of};
use crate::review_words::with_line;
#[cfg(test)]
use ruvi_plugin_sdk::protocol::Position;
use ruvi_plugin_sdk::protocol::methods;

/// The daemon's `writePolicy` under which a turn ends in a review.
pub(crate) const REVIEW_POLICY: &str = "review";
/// Title prefix of a turn's review tab.
const REVIEW_TITLE_PREFIX: &str = "Review";
/// Said of an open review whose files all changed on the same lines since.
const NOTHING_LEFT: &str = "nothing left to apply";
/// Said when the user's files already have all that a turn changed.
const NOTHING_NEW: &str = "Nothing changed: your files already have this work.";
/// Said of such work while an open review changes the same files.
const NOTHING_YET: &str = "Your files already have this work. It waits here because an open \
    review changes the same files: if you accept that one, this one shows the difference.";
/// Said of the file of a judging test.
const JUDGED_THIS_WORK: &str = "is the test of the plan that judged this work. \
    The agent did not write it.";

/// Runs the review of `target`'s last turn. `opened` gets the review's id
/// and note as soon as Ruvi opened it, before its map: the user may end it
/// from then on. The agent explains its work on the map, unless `again`: a
/// review from before shows only what it wrote then. Returns what else the chat shows, if anything.
///
/// # Errors
/// When the daemon or Ruvi refuses a call. The agent's work stays on its
/// branch, and the next turn's review holds it again.
pub async fn after_turn(
    host: &Host,
    target: &Target,
    reviews: &Reviews,
    opened: impl FnOnce(u64, String) + Send,
    again: bool,
) -> Result<Option<String>, String> {
    let since = reviews.since(target);
    let prepared = {
        let target = target.clone();
        tokio::task::spawn_blocking(move || prepare(&target, since))
            .await
            .map_err(|err| err.to_string())??
    };
    let Prepared {
        base,
        head,
        plan,
        walkthrough,
        explain,
    } = match prepared {
        PrepareOutcome::Prepared(prepared) => *prepared,
        PrepareOutcome::UnsupportedPolicy(policy) => {
            let branch = format!("{BRANCH_PREFIX}{}", target.id);
            return Ok(Some(format!(
                "daemon writePolicy is `{policy}` (only `{REVIEW_POLICY}` opens a review); \
                 changes stay on {branch}"
            )));
        }
    };
    if plan.is_empty() {
        reviews.reviewed(target, head).await;
        return Ok(None);
    }
    let work = Arc::new(Work {
        target: target.clone(),
        base,
        head,
        plan,
    });
    // Read before the files: a review that ends meanwhile still counts.
    let also_changed = reviews.tests.also_changed(&work);
    let mut review = assemble_review(host, &work).await?;
    let mut changes = review.proposed.clone();
    if changes.is_empty() {
        let mut same = review.gone.iter().map(|(path, _)| path);
        review.waits = same.any(|path| also_changed.contains(path));
        if !review.waits {
            return Ok(finish_held_only(host, target, reviews, &work, &review, walkthrough).await);
        }
        changes = nothing_in(&work, review.gone.iter().map(|(path, _)| path));
    }
    let shown: Opened = host
        .request(
            methods::REVIEW_PROPOSE,
            &json!({
                "title": format!("{REVIEW_TITLE_PREFIX} {}", target.id),
                "description": work.summary(&review),
                "changes": changes,
            }),
        )
        .await
        .map_err(|err| err.message)?;
    let note = work.note(shown.review, &review);
    reviews.tests.opened(OpenedReview {
        work: Arc::clone(&work),
        review: shown.review,
        files: review.clone(),
        raw_nodes: Vec::new(),
        nodes: Vec::new(),
        accepted: reviews.accepted.clone(),
        outcomes: reviews.outcomes.clone(),
        mutations: reviews.mutations.clone(),
    });
    let head = work.head.clone();
    reviews
        .proposed(target, shown.review, &work.base, head)
        .await;
    opened(shown.review, note);
    let Some(mut flow) = walkthrough else {
        return Ok(None);
    };
    let raw_nodes = nodes_of(&flow);
    point_into(&mut flow, &json!(shown.review), &review);
    match host.request::<_, Value>(methods::UI_FLOW_OPEN, &flow).await {
        Ok(answer) => {
            let id = &answer["flow"];
            reviews
                .mutations
                .opened(id, target, (&work.base, &work.head), &flow);
            let nodes = (raw_nodes, nodes_of(&flow));
            reviews.tests.mapped(host, shown.review, id, nodes);
            if explain {
                reviews.tests.explain(host, shown.review, again);
            }
            Ok(None)
        }
        Err(err) => Ok(Some(format!("no walkthrough: {}", err.message))),
    }
}

/// The agent's commits a review is about, and what they changed.
pub(crate) struct Work {
    pub target: Target,
    /// `base` and `head` of `review/prepare`.
    pub base: String,
    pub head: String,
    pub plan: Plan,
}

impl Work {
    /// Which file is the test that judged the work, what of `review` stays on
    /// the agent's branch, what both sides changed, and whether the user has
    /// it all already, if anything.
    pub(crate) fn summary(&self, review: &Review) -> Option<String> {
        let branch = format!("{BRANCH_PREFIX}{}", self.target.id);
        let test = self.plan.judging_test.as_ref();
        let test = test.filter(|path| review.proposed_paths.contains(*path));
        let test = test.map(|path| format!("{path} {JUDGED_THIS_WORK}"));
        let rest = review.summary(&branch, &self.plan.skipped);
        let nothing = if !review.proposed.is_empty() || review.gone.is_empty() {
            None
        } else if review.waits {
            Some(NOTHING_YET.to_owned())
        } else {
            rest.is_none().then(|| NOTHING_NEW.to_owned())
        };
        let parts: Vec<String> = test.into_iter().chain(rest).chain(nothing).collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }

    /// What the chat says of review `id`.
    pub(crate) fn note(&self, id: u64, review: &Review) -> String {
        let count = review.proposed.len();
        let files = if count == 1 { "file" } else { "files" };
        let mut note = if count == 0 {
            format!("Review {id} · {NOTHING_LEFT}")
        } else {
            format!("Review {id} · {count} {files}")
        };
        if let Some(summary) = self.summary(review) {
            let _ = write!(note, "\n{summary}");
        }
        note
    }
}

pub(crate) fn nodes_of(flow: &Value) -> Vec<Value> {
    flow["nodes"].as_array().cloned().unwrap_or_default()
}

/// What `work` proposes on the user's files as they are now: inspects open
/// buffers/disk for each changed file, sends diverged files through `review/join`, and returns the populated [`Review`].
pub(crate) async fn assemble_review(host: &Host, work: &Work) -> Result<Review, String> {
    let target = &work.target;
    let buffers = open_buffers(host).await.map_err(|err| err.message)?;
    let mut review = Review::default();
    let mut diverged = Vec::new();
    for change in work.plan.changes.iter().cloned() {
        if change.delete {
            review.add_deletion(&target.project_root, &buffers, change);
            continue;
        }
        let current = current(host, &target.project_root, &buffers, &change.path).await;
        let text = change.text.as_deref();
        if text.is_some_and(|text| review.has_already(&change.path, &current, text)) {
            continue;
        }
        if needs_join(&change, &current) {
            diverged.push((change, current));
        } else {
            review.add(&target.project_root, change, current);
        }
    }
    if !diverged.is_empty() {
        add_diverged(&mut review, work, diverged).await?;
    }
    review.left_out(work.plan.left_out.clone());
    Ok(review)
}

/// Joins the `diverged` files in the daemon and adds them to `review`.
async fn add_diverged(
    review: &mut Review,
    work: &Work,
    diverged: Vec<(Change, Current)>,
) -> Result<(), String> {
    let target = &work.target;
    let join_files: Vec<Value> = diverged
        .iter()
        .map(|(change, current)| {
            let text = match current {
                Current::Text { text, .. } => Some(text.as_str()),
                Current::Missing | Current::Unreadable => None,
            };
            json!({ "path": change.path, "current": text })
        })
        .collect();
    let joined = {
        let target = target.clone();
        let (base, head) = (work.base.clone(), work.head.clone());
        tokio::task::spawn_blocking(move || join_diverged(&target, &base, &head, &join_files))
            .await
            .map_err(|err| err.to_string())?
    };
    match joined {
        Ok(results) => {
            let mut by_path: HashMap<String, JoinFileResult> = results
                .into_iter()
                .map(|result| (result.path.clone(), result))
                .collect();
            for (change, current) in diverged {
                if let Some(result) = by_path.remove(&change.path) {
                    review.add_joined(&target.project_root, change.path, current, result);
                } else {
                    review.hold(change.path, "changed on both sides");
                }
            }
        }
        Err(err) => {
            let why = format!("changed on both sides ({err})");
            for (change, _) in diverged {
                review.hold(change.path, &why);
            }
            review.join_failed = Some(err);
        }
    }
    Ok(())
}

/// Points the walkthrough's review targets into review `id`. A node whose
/// file is not in the review loses its target and says why. Dual-edited symbols
/// (or file-level nodes for dual-edited files) are escalated to `risk`.
pub(crate) fn point_into(flow: &mut Value, id: &Value, review: &Review) {
    let Some(nodes) = flow["nodes"].as_array_mut() else {
        return;
    };
    for node in nodes {
        if node["target"]["kind"] != "review" {
            continue;
        }
        let file = node["target"]["file"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if review.proposed_paths.contains(&file) {
            node["target"]["review"] = id.clone();
            if let Some(symbols) = review.both_sides.get(&file) {
                mark_both_sides(node, &file, symbols);
            }
            if review.deletions.contains(&file) {
                add_to_body(node, GOES);
            }
            continue;
        }
        let gone = review.gone.iter().find(|(path, _)| *path == file);
        if let Some((_, why)) = gone.filter(|_| review.waits) {
            // The review has the file, with nothing to change.
            node["target"]["review"] = id.clone();
            add_to_body(node, &format!("Nothing to change now: {why}."));
            continue;
        }
        let why = review
            .held
            .iter()
            .chain(gone)
            .find(|(path, _)| *path == file)
            .map_or("not proposed", |(_, why)| why.as_str());
        add_to_body(node, &format!("Not in the review: {why}."));
        node["target"] = json!({ "kind": "none" });
    }
}

/// Escalates a walkthrough node to `risk` when it represents a dual-edited
/// symbol (or a collapsed file node containing dual-edited symbols).
fn mark_both_sides(node: &mut Value, file: &str, symbols: &[MarkedSymbol]) {
    let node_id = node["id"].as_str().unwrap_or_default();
    let is_node = |symbol: &MarkedSymbol| symbol_node_id(&symbol.key(file)) == node_id;
    let detail = if symbols.iter().any(is_node) {
        "Both sides changed this symbol.".to_owned()
    } else if node_id != file_node_id(file) {
        return;
    } else {
        let names = symbols
            .iter()
            .map(|sym| sym.qualname.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        format!("Both sides changed: {names}.")
    };
    node["kind"] = json!("risk");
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
    add_to_body(node, &detail);
}

/// Adds `line` to what `node` says.
fn add_to_body(node: &mut Value, line: &str) {
    let body = node["body"].as_str().unwrap_or_default();
    node["body"] = json!(clip(&with_line(body, line), MAX_NODE_BODY_CHARS));
}

/// Result of checking `daemon/status` and calling `review/prepare`.
enum PrepareOutcome {
    Prepared(Box<Prepared>),
    UnsupportedPolicy(String),
}

/// `review/prepare`, or [`PrepareOutcome::UnsupportedPolicy`] when the
/// daemon's `writePolicy` is not `review`.
fn prepare(target: &Target, since: Option<String>) -> Result<PrepareOutcome, String> {
    let client = DaemonClient::new(&target.socket);
    let status = client
        .call("daemon/status", &json!({}))
        .map_err(|err| err.to_string())?;
    let policy = status["writePolicy"].as_str().unwrap_or("unknown");
    if policy != REVIEW_POLICY {
        return Ok(PrepareOutcome::UnsupportedPolicy(policy.to_owned()));
    }
    let mut params = json!({ "repoPath": target.project_root, "id": target.id });
    if let Some(since) = since {
        params["since"] = json!(since);
    }
    let prepared = client
        .call("review/prepare", &params)
        .map_err(|err| err.to_string())?;
    serde_json::from_value(prepared)
        .map(|prepared| PrepareOutcome::Prepared(Box::new(prepared)))
        .map_err(|err| err.to_string())
}

/// Calls `review/join` on the daemon for the diverged files of `base..head`.
fn join_diverged(
    target: &Target,
    base: &str,
    head: &str,
    files: &[Value],
) -> Result<Vec<JoinFileResult>, String> {
    let params = json!({
        "repoPath": target.project_root,
        "id": target.id,
        "base": base,
        "head": head,
        "files": files,
    });
    let answer = DaemonClient::new(&target.socket)
        .call("review/join", &params)
        .map_err(|err| err.to_string())?;
    let response: JoinResponse = serde_json::from_value(answer).map_err(|err| err.to_string())?;
    Ok(response.results)
}

pub(crate) async fn open_buffers(host: &Host) -> Result<Vec<OpenBuffer>, HostError> {
    let state: Value = host.request(methods::EDITOR_STATE, &json!({})).await?;
    // `ruvi src/lib.rs` reports the path as typed, relative to Ruvi's folder.
    let cwd = Path::new(state["cwd"].as_str().unwrap_or_default());
    Ok(state["buffers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| serde_json::from_value::<OpenBuffer>(b.clone()).ok())
        .map(|open| OpenBuffer {
            path: cwd.join(&open.path),
            ..open
        })
        .collect())
}

/// The user's copy of `path`: its open buffer, else the file on disk.
pub(crate) async fn current(
    host: &Host,
    root: &Path,
    buffers: &[OpenBuffer],
    path: &str,
) -> Current {
    let file = root.join(path);
    let same = |open: &Path| {
        open == file
            || matches!(
                (open.canonicalize(), file.canonicalize()),
                (Ok(a), Ok(b)) if a == b
            )
    };
    if let Some(open) = buffers.iter().find(|b| same(&b.path)) {
        let read: Result<Value, HostError> = host
            .request(methods::EDITOR_TEXT, &json!({ "buffer": open.buffer }))
            .await;
        return match read {
            Ok(read) => match (read["text"].as_str(), read["version"].as_u64()) {
                (Some(text), Some(version)) => Current::Text {
                    text: text.to_owned(),
                    buffer: Some((open.buffer, version)),
                },
                _ => Current::Unreadable,
            },
            Err(_) => Current::Unreadable,
        };
    }
    match read_small_text(&file, MAX_REVIEW_BYTES) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Current::Missing,
        Err(_) => Current::Unreadable,
        Ok(text) => Current::Text { text, buffer: None },
    }
}

#[cfg(test)]
#[path = "review_join_tests.rs"]
mod join_tests;
#[cfg(test)]
#[path = "review_same_tests.rs"]
mod same_tests;
#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
