//! Sends accepted code to the agents that run (harness decision 0041).
//!
//! The daemon gets each file as it was before the user finished a review and
//! as it was right after. Undone code is sent the other way round. The texts
//! are kept only in memory, until this Ruvi closes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::daemon::DaemonClient;
use ruvi_harness_sandbox::plain_file::read_small_text;
use ruvi_harnessd::review::MAX_REVIEW_BYTES;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::chat::Target;
use ruvi_plugin_sdk::protocol::methods;

use crate::review_heads::lock;
use crate::review_proofs::OpenedReview;
use crate::review_wire::Before;

/// Daemon method that gives accepted code to the running agents.
const AGENT_ACCEPTED: &str = "agent/accepted";

/// One file a review changed.
#[derive(Clone)]
struct Change {
    /// Path from the root of the repository.
    path: String,
    before: Option<String>,
    after: Option<String>,
    /// Whether the user took it back.
    undone: bool,
}

impl Change {
    /// As `agent/accepted` takes it.
    fn wire(&self) -> Value {
        let (before, after) = if self.undone {
            (&self.after, &self.before)
        } else {
            (&self.before, &self.after)
        };
        json!({ "path": self.path, "before": before, "after": after })
    }
}

/// What the agents got of one review.
struct Sent {
    target: Target,
    /// By the path Ruvi has for each file.
    files: BTreeMap<String, Change>,
}

/// The accepted code the agents got, by review.
#[derive(Clone, Default)]
pub(crate) struct Shared {
    sent: Arc<Mutex<BTreeMap<u64, Sent>>>,
    /// One call at a time, so an agent gets the changes in order.
    sending: Arc<Mutex<()>>,
}

impl Shared {
    /// Takes the `review/resolved` of `opened`: sends what was accepted.
    pub(crate) fn accepted(&self, host: &Host, opened: Arc<OpenedReview>, params: &Value) {
        let applied = params["applied"].as_array().into_iter().flatten();
        let accepted = applied.filter(|f| f["acceptedHunks"].as_u64().is_some_and(|n| n > 0));
        let accepted: Vec<Value> = accepted.cloned().collect();
        if accepted.is_empty() {
            return;
        }
        let (shared, host) = (self.clone(), host.clone());
        tokio::spawn(async move {
            let target = opened.work.target.clone();
            let mut files = BTreeMap::new();
            for file in &accepted {
                let Some(name) = file["path"].as_str() else {
                    continue;
                };
                match change(&host, &target.project_root, &opened.files.befores, file).await {
                    Ok(change) => drop(files.insert(name.to_owned(), change)),
                    Err(why) => eprintln!("ruvi-harness: other agents don't get {name}: {why}"),
                }
            }
            let changes = files.values().map(Change::wire).collect();
            let sent = Sent {
                target: target.clone(),
                files,
            };
            lock(&shared.sent).insert(opened.review, sent);
            shared.send(target, changes);
        });
    }

    /// Takes a `review/undone`: the agents lose that code, or get it again.
    pub(crate) fn undone(&self, params: &Value) {
        let Some(review) = params["review"].as_u64() else {
            return;
        };
        let (target, changes) = {
            let mut all = lock(&self.sent);
            let Some(sent) = all.get_mut(&review) else {
                return;
            };
            let mut changes = Vec::new();
            for file in params["files"].as_array().into_iter().flatten() {
                let (name, undone) = (file["path"].as_str(), file["undone"].as_bool());
                let change = name.and_then(|name| sent.files.get_mut(name));
                if let (Some(change), Some(undone)) = (change, undone)
                    && change.undone != undone
                {
                    change.undone = undone;
                    changes.push(change.wire());
                }
            }
            (sent.target.clone(), changes)
        };
        self.send(target, changes);
    }

    fn send(&self, target: Target, files: Vec<Value>) {
        if files.is_empty() {
            return;
        }
        let sending = Arc::clone(&self.sending);
        tokio::task::spawn_blocking(move || {
            let _sending = lock(&sending);
            let params = json!({
                "repoPath": target.project_root,
                "id": target.id,
                "files": files,
            });
            if let Err(err) = DaemonClient::new(&target.socket).call(AGENT_ACCEPTED, &params) {
                eprintln!("ruvi-harness: accepted code did not reach the other agents: {err}");
            }
        });
    }
}

/// How the review changed `file`, one of `applied` in `review/resolved`.
async fn change(
    host: &Host,
    root: &Path,
    befores: &[Before],
    file: &Value,
) -> Result<Change, String> {
    let before = before_of(root, befores, file).ok_or("it is not known")?;
    let deleted = file["deleted"].as_bool().unwrap_or_default();
    Ok(Change {
        path: before.path.clone(),
        before: before.text.clone(),
        after: if deleted {
            None
        } else {
            Some(text_after(host, &root.join(&before.path), file).await?)
        },
        undone: false,
    })
}

/// The one of `befores`, the files of a review, that `file` is about, one of
/// `applied` in its `review/resolved`.
pub(crate) fn before_of<'a>(
    root: &Path,
    befores: &'a [Before],
    file: &Value,
) -> Option<&'a Before> {
    let path = PathBuf::from(file["path"].as_str().unwrap_or_default());
    let buffer = file["buffer"].as_u64();
    let real_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let is_it = |before: &&Before| {
        let own = root.join(&before.path);
        (before.buffer.is_some() && before.buffer == buffer)
            || own == path
            // Also of a file that isn't there.
            || real_root.join(&before.path) == path
            || matches!((own.canonicalize(), path.canonicalize()), (Ok(a), Ok(b)) if a == b)
    };
    befores.iter().find(is_it)
}

/// The text of `file` right after the review ended. What the user typed
/// since is theirs, so then there is none.
async fn text_after(host: &Host, path: &Path, file: &Value) -> Result<String, String> {
    if let Some(buffer) = file["buffer"].as_u64() {
        let params = json!({ "buffer": buffer });
        let read = host.request::<_, Value>(methods::EDITOR_TEXT, &params);
        let read = read.await.map_err(|err| err.message)?;
        if file["version"].as_u64() != read["version"].as_u64() {
            return Err("it was edited right after".to_owned());
        }
        return match read["text"].as_str() {
            Some(text) => Ok(text.to_owned()),
            None => Err("the editor gave no text".to_owned()),
        };
    }
    read_small_text(path, MAX_REVIEW_BYTES).map_err(|err| err.to_string())
}

#[cfg(test)]
#[path = "review_share_tests.rs"]
mod tests;
