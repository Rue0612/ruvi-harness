//! The review after a chat turn (`docs/walkthrough-design.md` §2).
//!
//! When the daemon's write policy is `review`, the end of a turn asks the
//! daemon for `review/prepare`: the agent's work since its last review. A
//! file goes into one `review/propose` only while the user's text is still
//! the text the agent started from, so nothing the user wrote since is
//! overwritten. Everything else is listed in the review's description, and
//! in the chat, for `git merge` of the agent's branch.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::review::text_sha256;
use ruvi_harnessd::walkthrough::{MAX_NODE_BODY_CHARS, clip};
use ruvi_harnessd::worktrees::BRANCH_PREFIX;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::chat::Target;
use crate::host::{Host, HostError};
use crate::protocol::{Position, methods};
use crate::review_mutants::Mutations;
use crate::review_proofs::{OpenedReview, add_proofs};

/// The daemon's `writePolicy` under which a turn ends in a review.
const REVIEW_POLICY: &str = "review";
/// Serialized bytes of file changes one `review/propose` carries at most.
/// Ruvi takes 8 MiB in one message; the rest is left for the envelope, the
/// title and the description.
const PROPOSE_BUDGET_BYTES: usize = 7 * 1024 * 1024;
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

/// `review/prepare`'s answer.
#[derive(Debug, Deserialize)]
pub(crate) struct Prepared {
    pub base: String,
    pub head: String,
    pub plan: Plan,
    /// `ui/flow/open` parameters whose review targets lack the review id;
    /// `None` when the daemon could not index the change.
    #[serde(default)]
    pub walkthrough: Option<Value>,
}

/// `review/propose`'s answer.
#[derive(Debug, Deserialize)]
struct Opened {
    review: u64,
}

/// What the agent changed, as the daemon read it.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Plan {
    #[serde(default)]
    pub changes: Vec<Change>,
    #[serde(default)]
    pub left_out: Vec<LeftOut>,
    #[serde(default)]
    pub skipped: Skipped,
}

impl Plan {
    fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.left_out.is_empty() && self.skipped.total() == 0
    }
}

/// One changed text file.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Change {
    pub path: String,
    /// SHA-256 of the text the agent started from; `None` for a new file.
    #[serde(default)]
    pub base_sha256: Option<String>,
    /// The text after the turn; `None` for a deletion.
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub delete: bool,
}

/// A changed file the daemon left out, and why.
#[derive(Debug, Deserialize)]
pub(crate) struct LeftOut {
    pub path: String,
    pub reason: String,
}

/// Entries git's diff left out.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Skipped {
    #[serde(default)]
    pub symlinks: usize,
    #[serde(default)]
    pub submodules: usize,
    #[serde(default)]
    pub unsafe_paths: usize,
    #[serde(default)]
    pub other: usize,
}

impl Skipped {
    fn total(&self) -> usize {
        self.symlinks + self.submodules + self.unsafe_paths + self.other
    }
}

/// The user's copy of a changed file.
#[derive(Debug)]
pub(crate) enum Current {
    /// No file and no buffer.
    Missing,
    /// The text, from the open buffer (with its id and version) or the disk.
    Text {
        text: String,
        buffer: Option<(u64, u64)>,
    },
    /// A file that is not UTF-8 text, or could not be read.
    Unreadable,
}

/// What one turn's review holds, built file by file.
#[derive(Clone, Debug, Default)]
pub(crate) struct Review {
    /// `review/propose` file changes.
    pub proposed: Vec<Value>,
    /// Their paths from the repository root.
    pub proposed_paths: BTreeSet<String>,
    /// Paths and why they stay on the agent's branch.
    pub held: Vec<(String, String)>,
    bytes: usize,
}

impl Review {
    /// Adds `change`: proposed when the user's `current` text is still the
    /// base text and the review has room, held otherwise.
    pub fn add(&mut self, root: &Path, change: Change, current: Current) {
        let Change {
            path,
            base_sha256,
            text,
            delete,
        } = change;
        let Some(text) = text.filter(|_| !delete) else {
            self.hold(path, "deleted; Ruvi's review cannot delete files yet");
            return;
        };
        let (old, buffer) = match (base_sha256, current) {
            (None, Current::Missing) => (String::new(), None),
            (Some(base), Current::Text { text, buffer }) if text_sha256(&text) == base => {
                (text, buffer)
            }
            _ => {
                self.hold(path, "changed on both sides");
                return;
            }
        };
        let proposal = proposal(root, &path, &old, buffer, &text);
        let size = proposal.to_string().len();
        if self.bytes + size > PROPOSE_BUDGET_BYTES {
            self.hold(path, "the review is full");
            return;
        }
        self.bytes += size;
        self.proposed.push(proposal);
        self.proposed_paths.insert(path);
    }

    /// Adds the files the daemon left out.
    pub fn left_out(&mut self, left_out: Vec<LeftOut>) {
        for LeftOut { path, reason } in left_out {
            let why = match reason.as_str() {
                "binary" => "binary",
                "too_large" => "too large to review",
                "review_full" => "the review is full",
                _ => "left out",
            };
            self.hold(path, why);
        }
    }

    fn hold(&mut self, path: String, why: &str) {
        self.held.push((path, why.to_owned()));
    }

    /// The held files for `branch`, one line each, or `None` when every
    /// change is proposed.
    pub fn summary(&self, branch: &str, skipped: &Skipped) -> Option<String> {
        if self.held.is_empty() && skipped.total() == 0 {
            return None;
        }
        let mut text = format!("Left on {branch} for git merge:");
        for (path, why) in &self.held {
            let _ = write!(text, "\n- {path}: {why}");
        }
        if skipped.total() > 0 {
            let _ = write!(
                text,
                "\n- {} entries git does not review here (symlinks, submodules, unsafe paths)",
                skipped.total()
            );
        }
        Some(text)
    }
}

/// One `review/propose` change: the whole of `old` becomes `new`.
fn proposal(root: &Path, path: &str, old: &str, buffer: Option<(u64, u64)>, new: &str) -> Value {
    let end = end_of(old);
    let edits = json!([{
        "start": Position { line: 0, col: 0 },
        "end": end,
        "text": new,
    }]);
    match buffer {
        Some((buffer, version)) => json!({ "buffer": buffer, "version": version, "edits": edits }),
        None => json!({ "path": root.join(path), "edits": edits }),
    }
}

/// The position just past the last character of `text`; `col` counts chars.
pub(crate) fn end_of(text: &str) -> Position {
    let line = text.matches('\n').count();
    let last = text.rfind('\n').map_or(text, |at| &text[at + 1..]);
    Position {
        line,
        col: last.chars().count(),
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
    let buffers = open_buffers(host).await.map_err(|err| err.message)?;
    let mut review = Review::default();
    for change in plan.changes {
        let current = current(host, &target.project_root, &buffers, &change.path).await;
        review.add(&target.project_root, change, current);
    }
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

/// Points the walkthrough's review targets into review `id`. A node whose
/// file is not in the review loses its target and says why.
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

/// An open buffer that has a file.
#[derive(Debug, Deserialize)]
struct OpenBuffer {
    buffer: u64,
    path: PathBuf,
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
#[path = "review_tests.rs"]
mod tests;
