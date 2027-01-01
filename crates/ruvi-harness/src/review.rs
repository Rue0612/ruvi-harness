//! The review after a chat turn (`docs/walkthrough-design.md` §2,
//! `docs/collective-design.md` §8).
//!
//! When the daemon's write policy is `review`, the end of a turn asks the
//! daemon for `review/prepare`: the agent's work since its last review. A
//! file whose user copy still matches the agent's base goes straight into
//! `review/propose`. Diverged files go through the daemon's confined 3-way
//! `review/join`; clean joins are proposed (with dual-edited Rust symbols
//! marked in the description and walkthrough), and conflicts stay on the
//! agent's branch. A file the agent deleted is proposed as a
//! deletion while the user's copy is the one the agent started from.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use crate::daemon::DaemonClient;
use ruvi_harnessd::chats::sent::SentCode;
#[cfg(test)]
use ruvi_harnessd::review::{MAX_REVIEW_BYTES, text_sha256};
use ruvi_harnessd::worktrees::BRANCH_PREFIX;
#[cfg(test)]
use ruvi_plugin_sdk::protocol::Position;
use ruvi_plugin_sdk::protocol::{PULL_REQUEST_REFUSED, methods};
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde_json::{Value, json};

use crate::chat::Target;
pub use crate::review_heads::Reviews;
use crate::review_io;
use crate::review_points::point_into;
use crate::review_proofs::OpenedReview;
use crate::review_pull_text::Pull;
use crate::review_rejoin::nothing_in;
pub(crate) use crate::review_wire::{
    Change, Current, JoinFileResult, JoinResponse, OpenBuffer, Opened, Plan, Prepared, Review,
};
#[cfg(test)]
pub(crate) use crate::review_wire::{
    LeftOut, PROPOSE_BUDGET_BYTES, Skipped, end_of, json_byte_len,
};

/// The daemon's `writePolicy` under which a turn ends in a review.
pub(crate) const REVIEW_POLICY: &str = "review";
/// Title prefix of a turn's review tab.
const REVIEW_TITLE_PREFIX: &str = "Review";
/// Said of an open review whose files all changed on the same lines since.
const NOTHING_LEFT: &str = "nothing left to apply";
/// Said when the user's files already have all that a turn changed.
const NOTHING_NEW: &str = "Nothing changed: your files already have this work.";
/// The same when it is the chat's pull request that has it.
const NOTHING_NEW_THERE: &str =
    "Nothing changed: the pull request of this chat already has this work.";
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
    let (since, added) = (reviews.since(target), reviews.sent.added(target));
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
        title,
        of_team,
        pull_request,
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
    reviews.sent.prepared(target, added, pull_request);
    if plan.is_empty() {
        reviews.reviewed(target, head).await;
        return Ok(None);
    }
    let work = Arc::new(Work {
        target: target.clone(),
        base,
        head,
        plan,
        title,
        of_team,
    });
    // Read before the files: a review that ends meanwhile still counts.
    let also_changed = reviews.tests.also_changed(&work);
    let mut on = reviews.sent.of(target);
    let (shown, review, pull) = loop {
        let (review, changes) = to_show(host, &work, on.as_ref(), &also_changed).await?;
        if changes.is_empty() {
            reviews.reviewed(target, work.head.clone()).await;
            return Ok(work.summary(&review));
        }
        let mut pull = Pull {
            on: on.take(),
            sent: reviews.sent.clone(),
            ..Pull::default()
        };
        match propose(host, &work, &review, &changes, &mut pull).await {
            // The review is on the user's files then, as without one.
            Err(err) if err.code == PULL_REQUEST_REFUSED && pull.on.is_some() => {}
            shown => break (shown.map_err(|err| err.message)?, review, pull),
        }
    };
    let note = work.note(shown.review, &review);
    reviews.tests.opened(OpenedReview {
        work: Arc::clone(&work),
        review: shown.review,
        files: review.clone(),
        raw_nodes: Vec::new(),
        nodes: Vec::new(),
        accepted: reviews.accepted.clone(),
        outcomes: reviews.outcomes.clone(),
        checks: reviews.checks.clone(),
        pull,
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
                .checks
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

/// The review of `work` and the changes Ruvi shows for it: none when the user
/// has it all already, unless a review that changes a file of `also_changed`
/// may end that.
async fn to_show(
    host: &Host,
    work: &Work,
    on: Option<&SentCode>,
    also_changed: &BTreeSet<String>,
) -> Result<(Review, Vec<Value>), String> {
    let mut review = assemble_review(host, work, on).await?;
    if !review.proposed.is_empty() {
        let changes = review.proposed.clone();
        return Ok((review, changes));
    }
    let same = review.gone.iter().map(|(path, _)| path);
    review.waits = same.clone().any(|path| also_changed.contains(path));
    let changes = if review.waits {
        nothing_in(work, same, on)
    } else {
        Vec::new()
    };
    Ok((review, changes))
}

/// Opens `review` in Ruvi with `changes`, on what `pull` has.
async fn propose(
    host: &Host,
    work: &Work,
    review: &Review,
    changes: &[Value],
    pull: &mut Pull,
) -> Result<Opened, HostError> {
    pull.told = pull.wire(work, &[]);
    let params = json!({
        "title": format!("{REVIEW_TITLE_PREFIX} {}", work.target.id),
        "description": work.summary(review),
        "changes": changes,
        "pullRequest": pull.told,
    });
    host.request(methods::REVIEW_PROPOSE, &params).await
}

/// The agent's commits a review is about, and what they changed.
pub(crate) struct Work {
    pub target: Target,
    /// `base` and `head` of `review/prepare`.
    pub base: String,
    pub head: String,
    pub plan: Plan,
    /// What the user asked the agent's chat for first.
    pub title: Option<String>,
    /// Whether the agent does a task of a team.
    pub of_team: bool,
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
            let mut gone = review.gone.iter();
            let there = gone.all(|(path, _)| review.from_pull.contains(path));
            let nothing = if there {
                NOTHING_NEW_THERE
            } else {
                NOTHING_NEW
            };
            rest.is_none().then(|| nothing.to_owned())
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

/// What `work` proposes on the user's files as they are now, or for the files
/// in `sent` on what the chat's pull request has: inspects open
/// buffers/disk for each changed file, sends diverged files through `review/join`, and returns the populated [`Review`].
pub(crate) async fn assemble_review(
    host: &Host,
    work: &Work,
    sent: Option<&SentCode>,
) -> Result<Review, String> {
    let target = &work.target;
    let buffers = open_buffers(host).await.map_err(|err| err.message)?;
    let changes = work.plan.changes.clone();
    let non_delete_paths: Vec<String> = changes
        .iter()
        .filter(|change| {
            !change.delete && sent.is_none_or(|sent| sent.file(&change.path).is_none())
        })
        .map(|change| change.path.clone())
        .collect();
    let currents = if non_delete_paths.is_empty() {
        Vec::new()
    } else {
        review_io::resolve_current_files(
            host,
            target.project_root.clone(),
            buffers.clone(),
            non_delete_paths,
        )
        .await?
    };
    let root = target.project_root.clone();
    let left_out = work.plan.left_out.clone();
    let solving = sent.map(|sent| sent.solving.clone()).unwrap_or_default();
    let sent = sent.cloned();
    let (mut review, diverged) = tokio::task::spawn_blocking(move || {
        let mut review = Review::default();
        let mut diverged = Vec::new();
        let mut currents = currents.into_iter();
        for change in changes {
            let there = sent.as_ref().and_then(|sent| sent.file(&change.path));
            if change.delete {
                match there {
                    Some(file) => {
                        review.add_deletion_on_pull(&root, change, file.after.as_deref());
                    }
                    None => review.add_deletion(&root, &buffers, change),
                }
                continue;
            }
            let current = if let Some(file) = there {
                review.from_pull.insert(change.path.clone());
                Current::of(file.after.clone())
            } else {
                currents.next().unwrap_or(Current::Unreadable)
            };
            let text = change.text.as_deref();
            if text.is_some_and(|text| review.has_already(&change.path, &current, text)) {
                continue;
            }
            if let Some(item) = review.classify_change(&root, change, current) {
                diverged.push(item);
            }
        }
        (review, diverged)
    })
    .await
    .map_err(|err| err.to_string())?;
    if !diverged.is_empty() {
        let target = target.clone();
        let (base, head) = (work.base.clone(), work.head.clone());
        review = tokio::task::spawn_blocking(move || {
            apply_joined(&target, &base, &head, &mut review, diverged);
            review
        })
        .await
        .map_err(|err| err.to_string())?;
    }
    review.left_out(left_out);
    let solving = solving.into_iter();
    review.solves = solving
        .filter(|path| review.proposed_paths.contains(path))
        .collect();
    Ok(review)
}

/// Calls `review/join` on the daemon for `diverged` files and folds the results
/// into `review` in `plan.changes` order.
fn apply_joined(
    target: &Target,
    base: &str,
    head: &str,
    review: &mut Review,
    diverged: Vec<(Change, Current)>,
) {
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
    match join_diverged(target, base, head, &join_files) {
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
    review_io::resolve_single(host, root.to_path_buf(), buffers.to_vec(), path.to_owned()).await
}

#[cfg(test)]
#[path = "review_join_tests.rs"]
mod join_tests;
#[cfg(test)]
#[path = "review_perf_tests.rs"]
mod perf_tests;
#[cfg(test)]
#[path = "review_same_tests.rs"]
mod same_tests;
#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
