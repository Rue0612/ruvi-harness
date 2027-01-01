//! The way to a pull request that nobody read first (decision 0155).
//!
//! The user asked the agent for the pull request itself. Once the tests ended
//! and the agent wrote its title, the daemon looks for secrets in what Ruvi
//! would push, and only then is Ruvi told that it may ask the user. Anything
//! else ends in the normal review, and the chat says why.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use ruvi_harnessd::proofs::GATES_NODE_ID;
use ruvi_plugin_sdk::protocol::methods;
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::{Tests, Waiting};
use crate::chat_output::clean;
use crate::daemon::DaemonClient;
use crate::review_heads::lock;
use crate::review_proofs::{OpenedReview, PROOF_PROBLEMS_NODE_ID};
use crate::review_pull_text::Direct;
use crate::review_share::before_of;

/// Daemon method that looks for secrets.
const REVIEW_SECRETS: &str = "review/secrets";
/// Said in the chat while the tests run.
const WAITS: &str = "For a pull request: Ruvi asks you when the tests end";
/// Said once Ruvi was told.
const CHECKED: &str = "Checked for a pull request: no known secret is in it";
/// Opens why the user reads the review after all.
const READ_IT: &str = "No pull request before you read this review:";
const NOT_TESTED: &str = "nothing was tested";
const MAP_CLOSED: &str = "its map was closed before the tests ended";
const TESTS_STOPPED: &str = "some tests could not run";
const CHECK_FAILED: &str = "a check did not pass";
const NOT_ALL: &str = "a part of the work is not in it";
const NOTHING: &str = "it proposes nothing now";

impl Waiting {
    /// Its map is gone, and with it the tests that a pull request needs.
    pub(super) fn map_closed(&self) {
        if self.opened.pull.direct != Direct::No && !self.is_tested() {
            read_first(&self.opened, MAP_CLOSED);
        }
    }

    /// Whether its last tests are of the files as they are now.
    fn is_tested(&self) -> bool {
        !self.stale && !self.joining && !self.testing && self.proven == Some(self.wanted)
    }
}

impl Tests {
    /// Says in the chat what comes of `review`, when it is for a pull
    /// request: without a `map`, nothing tests it.
    pub(crate) fn direct_waits(&self, review: u64, map: bool) {
        let Some(opened) = self.for_direct(review) else {
            return;
        };
        if map {
            opened.outcomes.direct(review, WAITS.to_owned());
        } else {
            read_first(&opened, NOT_TESTED);
        }
    }

    /// Ruvi opened no map for `review`, and said `why`. Answers what the chat
    /// shows of that.
    pub(crate) fn has_no_map(&self, review: u64, why: &str) -> String {
        self.direct_waits(review, false);
        format!("no walkthrough: {why}")
    }

    fn for_direct(&self, review: u64) -> Option<Arc<OpenedReview>> {
        let opened = self.waiting(review)?;
        (opened.pull.direct != Direct::No).then_some(opened)
    }

    /// Has Ruvi ask the user for the pull request of `review`, when nothing
    /// is missing and nothing speaks against it.
    pub(super) async fn ask_direct(&self, host: &Host, review: u64) {
        let Some((opened, wanted)) = self.ready(review) else {
            return;
        };
        let why = match why_read(&opened) {
            Some(why) => Err(why.to_owned()),
            None => without_secrets(&opened).await,
        };
        if let Err(why) = why {
            return read_first(&opened, &why);
        }
        let Some(told) = self.send_direct(host, &opened, wanted) else {
            return;
        };
        match told.await {
            Ok(_) => opened.outcomes.direct(review, CHECKED.to_owned()),
            Err(err) => read_first(&opened, &err.message),
        }
    }

    /// `review` and which state of the files it is of, once its tests ended
    /// and its text is written.
    fn ready(&self, review: u64) -> Option<(Arc<OpenedReview>, u64)> {
        let state = lock(&self.0);
        let waiting = state.open.get(&review)?;
        let ready = waiting.is_tested() && waiting.opened.pull.direct == Direct::AfterTests;
        ready.then(|| (Arc::clone(&waiting.opened), waiting.wanted))
    }

    /// Sends what was `checked` of the files of `wanted`, unless the review
    /// is another by now: then it is checked again.
    ///
    /// **Safest:** it is sent under the lock. A review whose files change
    /// counts up under the same lock before Ruvi gets them, so Ruvi never
    /// asks about code that was not checked.
    fn send_direct(
        &self,
        host: &Host,
        checked: &OpenedReview,
        wanted: u64,
    ) -> Option<Sending<Value>> {
        let state = lock(&self.0);
        let waiting = state.open.get(&checked.review)?;
        let same = waiting.is_tested()
            && waiting.wanted == wanted
            && waiting.opened.pull.told == checked.pull.told;
        if !same {
            return None;
        }
        let mut pull = checked.pull.told.clone();
        pull["direct"] = json!(true);
        let params = json!({ "review": checked.review, "changes": [], "pullRequest": pull });
        Some(send_now(host, methods::REVIEW_UPDATE, params))
    }
}

/// Says in the chat that the user reads `opened` after all.
fn read_first(opened: &OpenedReview, why: &str) {
    let line = format!("{READ_IT} {}", clean(why).replace('\n', " "));
    opened.outcomes.direct(opened.review, line);
}

/// Why the user should read `opened`, from what the harness knows already.
fn why_read(opened: &OpenedReview) -> Option<&'static str> {
    let (files, skipped) = (&opened.files, opened.work.plan.skipped.total());
    let tests = &opened.pull.tests;
    let failed = |node: &Value| node["id"] == GATES_NODE_ID && node["kind"] == "risk";
    if files.proposed.is_empty() {
        Some(NOTHING)
    } else if !files.held.is_empty() || skipped > 0 {
        Some(NOT_ALL)
    } else if tests.iter().any(|n| n["id"] == PROOF_PROBLEMS_NODE_ID) {
        Some(TESTS_STOPPED)
    } else {
        tests.iter().any(failed).then_some(CHECK_FAILED)
    }
}

/// Has the daemon look for secrets in what Ruvi would push of `opened`.
///
/// # Errors
/// Where one is, without showing it, or why nothing could be checked.
async fn without_secrets(opened: &OpenedReview) -> Result<(), String> {
    let params = pushed(opened).ok_or("its files could not be checked for secrets")?;
    let socket = opened.work.target.socket.clone();
    let call = move || DaemonClient::new(socket).call(REVIEW_SECRETS, &params);
    let answer = tokio::task::spawn_blocking(call)
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())?;
    let found: Vec<String> = serde_json::from_value(answer["found"].clone())
        .map_err(|_| "the check for secrets gave no answer".to_owned())?;
    if found.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} has what looks like a secret",
        found.join(" and ")
    ))
}

/// The parameters of [`REVIEW_SECRETS`]: all that leaves with `opened`. None
/// when a change can't be told.
fn pushed(opened: &OpenedReview) -> Option<Value> {
    let root = &opened.work.target.project_root;
    let file = |change: &Value| {
        let before = before_of(root, &opened.files.befores, change)?;
        let after = if change["delete"] == true {
            None
        } else {
            // The review replaces each file whole.
            let [edit] = change["edits"].as_array()?.as_slice() else {
                return None;
            };
            Some(edit["text"].as_str()?)
        };
        Some(json!({ "path": before.path, "before": before.text, "after": after }))
    };
    let files: Option<Vec<Value>> = opened.files.proposed.iter().map(file).collect();
    let told = &opened.pull.told;
    let body = told["body"].as_array().into_iter().flatten();
    let body: Vec<&str> = body.filter_map(|part| part["text"].as_str()).collect();
    Some(json!({
        "repoPath": root,
        "id": opened.work.target.id,
        "files": files?,
        "title": told["title"].as_str().unwrap_or_default(),
        "text": body.join("\n"),
    }))
}

/// A request that Ruvi gets in the order it was made.
pub(super) type Sending<R> = Pin<Box<dyn Future<Output = Result<R, HostError>> + Send>>;

/// Sends the request `method` at once, and answers what waits for its result.
/// A future does nothing before its first poll, so this polls it here.
pub(super) fn send_now<R: DeserializeOwned + Send + 'static>(
    host: &Host,
    method: &'static str,
    params: impl Serialize + Send + Sync + 'static,
) -> Sending<R> {
    let host = host.clone();
    let mut sending: Sending<R> =
        Box::pin(async move { host.request::<_, R>(method, &params).await });
    match sending
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(result) => Box::pin(std::future::ready(result)),
        Poll::Pending => sending,
    }
}
