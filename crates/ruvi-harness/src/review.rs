//! The review after a chat turn (`docs/walkthrough-design.md` §2,
//! `docs/collective-design.md` §8).
//!
//! When the daemon's write policy is `review`, the end of a turn asks the
//! daemon for `review/prepare`: the agent's work since its last review. A
//! file whose user copy still matches the agent's base goes straight into
//! `review/propose`. Diverged files go through the daemon's confined 3-way
//! `review/join`; clean joins are proposed (with dual-edited Rust symbols
//! marked in the description and walkthrough), and conflicts stay on the
//! agent's branch for `git merge`.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::join::MarkedSymbol;
#[cfg(test)]
use ruvi_harnessd::review::text_sha256;
use ruvi_harnessd::walkthrough::{MAX_NODE_BODY_CHARS, clip};
use ruvi_harnessd::worktrees::BRANCH_PREFIX;
use serde_json::{Value, json};

use crate::chat::Target;
use crate::host::{Host, HostError};
#[cfg(test)]
use crate::protocol::Position;
use crate::protocol::methods;
use crate::review_mutants::Mutations;
use crate::review_proofs::{OpenedReview, add_proofs};
#[cfg(test)]
pub(crate) use crate::review_wire::{Change, LeftOut, PROPOSE_BUDGET_BYTES, Skipped, end_of};
pub(crate) use crate::review_wire::{
    Current, JoinFileResult, JoinResponse, OpenBuffer, Opened, Prepared, Review, needs_join,
};

/// The daemon's `writePolicy` under which a turn ends in a review.
const REVIEW_POLICY: &str = "review";
/// Title prefix of a turn's review tab.
const REVIEW_TITLE_PREFIX: &str = "Review";

/// The head each agent's last review ended at, so the next review holds only
/// later work.
#[derive(Clone, Default)]
pub struct Reviews {
    heads: Arc<Mutex<HashMap<(PathBuf, String), String>>>,
    /// The open walkthroughs that can test their tests.
    pub(crate) mutations: Mutations,
}

impl Reviews {
    fn lock(&self) -> MutexGuard<'_, HashMap<(PathBuf, String), String>> {
        self.heads.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn key(target: &Target) -> (PathBuf, String) {
        (target.project_root.clone(), target.id.clone())
    }

    fn since(&self, target: &Target) -> Option<String> {
        self.lock().get(&Self::key(target)).cloned()
    }

    fn reviewed(&self, target: &Target, head: String) {
        self.lock().insert(Self::key(target), head);
    }
}

/// Runs the review of `target`'s last turn. `opened` gets the review's id
/// and note as soon as Ruvi opened it, before its map: the user may end it
/// from then on. Returns what else the chat shows, if anything.
///
/// # Errors
/// When the daemon or Ruvi refuses a call. The agent's work stays on its
/// branch, and the next turn's review holds it again.
pub async fn after_turn(
    host: &Host,
    target: &Target,
    reviews: &Reviews,
    opened: impl FnOnce(u64, String) + Send,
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
    } = match prepared {
        PrepareOutcome::Prepared(prepared) => prepared,
        PrepareOutcome::UnsupportedPolicy(policy) => {
            let branch = format!("{BRANCH_PREFIX}{}", target.id);
            return Ok(Some(format!(
                "daemon writePolicy is `{policy}` (only `{REVIEW_POLICY}` opens a review); \
                 changes stay on {branch}"
            )));
        }
    };
    if plan.is_empty() {
        reviews.reviewed(target, head);
        return Ok(None);
    }
    let mut review = assemble_review(host, target, &base, &head, plan.changes).await?;
    review.left_out(plan.left_out);
    let branch = format!("{BRANCH_PREFIX}{}", target.id);
    let summary = review.summary(&branch, &plan.skipped);
    if review.proposed.is_empty() {
        reviews.reviewed(target, head);
        return Ok(summary);
    }
    let count = review.proposed.len();
    let shown: Opened = host
        .request(
            methods::REVIEW_PROPOSE,
            &json!({
                "title": format!("{REVIEW_TITLE_PREFIX} {}", target.id),
                "description": summary,
                "changes": review.proposed,
            }),
        )
        .await
        .map_err(|err| err.message)?;
    reviews.reviewed(target, head.clone());
    let files = if count == 1 { "file" } else { "files" };
    let mut note = format!("Review {} · {count} {files}", shown.review);
    if let Some(summary) = summary {
        let _ = write!(note, "\n{summary}");
    }
    opened(shown.review, note);
    let Some(mut flow) = walkthrough else {
        return Ok(None);
    };
    let review_id = json!(shown.review);
    point_into(&mut flow, &review_id, &review);
    match host.request::<_, Value>(methods::UI_FLOW_OPEN, &flow).await {
        Ok(shown) => {
            reviews
                .mutations
                .opened(&shown["flow"], target, &base, &head, &flow["nodes"]);
            let opened = OpenedReview {
                target: target.clone(),
                base,
                head,
                flow: shown["flow"].clone(),
                review: review_id,
                files: review,
            };
            tokio::spawn(add_proofs(host.clone(), opened));
            Ok(None)
        }
        Err(err) => Ok(Some(format!("no walkthrough: {}", err.message))),
    }
}

/// Inspects open buffers/disk for each changed file, sends diverged files
/// through `review/join`, and returns the populated [`Review`].
async fn assemble_review(
    host: &Host,
    target: &Target,
    base: &str,
    head: &str,
    changes: Vec<crate::review_wire::Change>,
) -> Result<Review, String> {
    let buffers = open_buffers(host).await.map_err(|err| err.message)?;
    let mut review = Review::default();
    let mut diverged = Vec::new();
    for change in changes {
        let current = current(host, &target.project_root, &buffers, &change.path).await;
        if needs_join(&change, &current) {
            diverged.push((change, current));
        } else {
            review.add(&target.project_root, change, current);
        }
    }
    if diverged.is_empty() {
        return Ok(review);
    }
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
        let base = base.to_owned();
        let head = head.to_owned();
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
        }
    }
    Ok(review)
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
            continue;
        }
        let why = review
            .held
            .iter()
            .find(|(path, _)| *path == file)
            .map_or("not proposed", |(_, why)| why.as_str());
        let body = node["body"].as_str().unwrap_or_default();
        let body = clip(
            &format!("{body} Not in the review: {why}."),
            MAX_NODE_BODY_CHARS,
        );
        node["body"] = json!(body);
        node["target"] = json!({ "kind": "none" });
    }
}

/// Escalates a walkthrough node to `risk` when it represents a dual-edited
/// symbol (or a collapsed file node containing dual-edited symbols).
fn mark_both_sides(node: &mut Value, file: &str, symbols: &[MarkedSymbol]) {
    let node_id = node["id"].as_str().unwrap_or_default();
    let detail = if node_id.starts_with("sym:") {
        let matched = symbols
            .iter()
            .any(|sym| format!("sym:{file}:{}:{}", sym.qualname, sym.kind) == node_id);
        if !matched {
            return;
        }
        " Both sides changed this symbol.".to_owned()
    } else {
        let names = symbols
            .iter()
            .map(|sym| sym.qualname.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        format!(" Both sides changed: {names}.")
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
    let body = node["body"].as_str().unwrap_or_default();
    node["body"] = json!(clip(&format!("{body}{detail}"), MAX_NODE_BODY_CHARS));
}

/// Result of checking `daemon/status` and calling `review/prepare`.
enum PrepareOutcome {
    Prepared(Prepared),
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
        .map(PrepareOutcome::Prepared)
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

async fn open_buffers(host: &Host) -> Result<Vec<OpenBuffer>, HostError> {
    let state: Value = host.request(methods::EDITOR_STATE, &json!({})).await?;
    Ok(state["buffers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| serde_json::from_value(b.clone()).ok())
        .collect())
}

/// The user's copy of `path`: its open buffer, else the file on disk.
async fn current(host: &Host, root: &Path, buffers: &[OpenBuffer], path: &str) -> Current {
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
    match std::fs::read(&file) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Current::Missing,
        Err(_) => Current::Unreadable,
        Ok(bytes) => String::from_utf8(bytes).map_or(Current::Unreadable, |text| Current::Text {
            text,
            buffer: None,
        }),
    }
}

#[cfg(test)]
#[path = "review_join_tests.rs"]
mod join_tests;
#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
