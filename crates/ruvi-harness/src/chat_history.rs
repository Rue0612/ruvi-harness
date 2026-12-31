//! Keeps what every chat shows in the daemon, and reads it back (harness
//! decision `0024`).
//!
//! One thread does both, in order: a chat opened again shows all that the
//! tab before it did.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher as _, RandomState};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ruvi_harnessd::chats::messages::Block;
use ruvi_harnessd::client::ClientError;

use crate::daemon::DaemonClient;
use ruvi_plugin_sdk::protocol::{Level, MessageParams, methods};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::chat::{Target, locate};
use ruvi_plugin_sdk::tokio::host::Host;

/// Most blocks sent in one call. A full one takes 128 KiB, and a call to
/// the daemon at most 4 MiB.
pub const TOGETHER: usize = 16;
/// How long a plugin that ends waits for the last blocks. Ruvi stops it
/// after two seconds.
const LAST_WAIT: Duration = Duration::from_secs(1);

/// Maximum restarts when a concurrent save or compaction invalidates a
/// multi-page read cursor.
const MAX_READ_RETRIES: usize = 5;

enum Job {
    Save(Target, Block),
    /// All blocks of the turn with this key were sent before.
    TurnSaved(Target, String),
    Read(Target, oneshot::Sender<Result<Vec<Block>, String>>),
    /// Tells that everything before it is done.
    Done(oneshot::Sender<()>),
}

/// Saves and reads the chats of this Ruvi.
#[derive(Clone)]
pub struct Saver {
    jobs: Sender<Job>,
    /// The keys of the turns whose message this Ruvi sent.
    sent: Arc<Mutex<HashSet<String>>>,
}

#[derive(Deserialize)]
struct Page {
    blocks: Vec<Block>,
    next: Option<usize>,
    #[serde(default)]
    revision: Option<u64>,
    #[serde(default)]
    reset: bool,
}

impl Saver {
    /// Tells `host`'s user the first time a chat can't be saved.
    pub fn new(host: Host) -> Self {
        let (jobs, todo) = channel();
        std::thread::spawn(move || work(&todo, &host));
        Self {
            jobs,
            sent: Arc::default(),
        }
    }

    /// This Ruvi sent the message of turn `key`.
    pub fn mark_sent(&self, key: &str) {
        self.sent().insert(key.to_owned());
    }

    /// Whether it did.
    #[must_use]
    pub fn was_sent(&self, key: &str) -> bool {
        self.sent().contains(key)
    }

    fn sent(&self) -> MutexGuard<'_, HashSet<String>> {
        self.sent.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Saves `block` of `target`'s chat, or changes it.
    pub fn save(&self, target: &Target, block: Block) {
        let _ = self.jobs.send(Job::Save(target.clone(), block));
    }

    /// Has the daemon forget turn `key` of `target`'s chat, unless one of the
    /// chat's blocks before this was not saved.
    pub fn turn_saved(&self, target: &Target, key: &str) {
        let job = Job::TurnSaved(target.clone(), key.to_owned());
        let _ = self.jobs.send(job);
    }

    /// What `target`'s chat showed, oldest first.
    pub async fn read(&self, target: &Target) -> Result<Vec<Block>, String> {
        let (tx, rx) = oneshot::channel();
        let _ = self.jobs.send(Job::Read(target.clone(), tx));
        rx.await.unwrap_or_else(|err| Err(err.to_string()))
    }

    /// Waits a moment until everything is saved.
    pub async fn finish(&self) {
        let (tx, rx) = oneshot::channel();
        let _ = self.jobs.send(Job::Done(tx));
        let _ = tokio::time::timeout(LAST_WAIT, rx).await;
    }
}

/// Does each job until every [`Saver`] is gone.
fn work(todo: &Receiver<Job>, host: &Host) {
    let (mut next, mut told) = (None, false);
    // The chats with a block that was not saved since their last turn.
    let mut unsaved: Vec<Target> = Vec::new();
    while let Some(job) = next.take().or_else(|| todo.recv().ok()) {
        match job {
            Job::Save(target, block) => {
                let mut blocks = vec![block];
                while next.is_none() && blocks.len() < TOGETHER {
                    match todo.try_recv() {
                        Ok(Job::Save(same, block)) if same == target => blocks.push(block),
                        Ok(other) => next = Some(other),
                        Err(_) => break,
                    }
                }
                let saved = call(&target, "chat/save", json!({ "blocks": blocks }));
                let Err(err) = saved else {
                    continue;
                };
                if !unsaved.contains(&target) {
                    unsaved.push(target);
                }
                // The turn already says that the daemon is gone.
                if !told && !matches!(err, ClientError::NotRunning(_)) {
                    told = true;
                    let params = MessageParams {
                        message: format!("chats are not saved: {err}"),
                        level: Level::Warn,
                    };
                    let _ = host.start_request(methods::UI_NOTIFY, &params);
                }
            }
            Job::TurnSaved(target, key) => {
                if let Some(at) = unsaved.iter().position(|chat| *chat == target) {
                    // The daemon keeps the turn, and the chat opened again
                    // shows and saves it.
                    unsaved.swap_remove(at);
                } else if let Err(err) = call(&target, "turn/saved", json!({ "key": key })) {
                    eprintln!("ruvi-harness: a turn is shown again: {err}");
                }
            }
            Job::Read(target, answer) => {
                let _ = answer.send(read(&target).map_err(|err| err.to_string()));
            }
            Job::Done(answer) => {
                let _ = answer.send(());
            }
        }
    }
}

/// Calls `method` on `target`'s chat, with `params` besides.
fn call(target: &Target, method: &str, mut params: Value) -> Result<Value, ClientError> {
    params["repoPath"] = json!(target.project_root);
    params["id"] = json!(target.id);
    DaemonClient::new(&target.socket).call(method, &params)
}

fn read(target: &Target) -> Result<Vec<Block>, ClientError> {
    let mut retries = 0;
    loop {
        let (mut blocks, mut from, mut revision) = (Vec::new(), Some(0), None);
        let mut restarted = false;
        while let Some(start) = from {
            let mut params = json!({ "from": start });
            if let Some(rev) = revision {
                params["revision"] = json!(rev);
            }
            let page: Page = serde_json::from_value(call(target, "chat/read", params)?)?;
            if page.reset {
                restarted = true;
                break;
            }
            blocks.extend(page.blocks);
            if page.revision.is_some() {
                revision = page.revision;
            }
            // Never back: a daemon that errs must not keep this going.
            from = page.next.filter(|next| *next > start);
        }
        if !restarted {
            return Ok(latest(blocks));
        }
        retries += 1;
        if retries > MAX_READ_RETRIES {
            return Err(ClientError::Io(std::io::Error::other(
                "chat history changed repeatedly while reading",
            )));
        }
    }
}

/// Each block once, in its first place with its latest text: one that
/// changed while the pages were read comes again in a later page.
fn latest(blocks: Vec<Block>) -> Vec<Block> {
    let mut places = HashMap::new();
    let mut shown: Vec<Block> = Vec::with_capacity(blocks.len());
    for block in blocks {
        match places.entry((block.writer.clone(), block.block)) {
            Entry::Occupied(at) => shown[*at.get()] = block,
            Entry::Vacant(at) => {
                at.insert(shown.len());
                shown.push(block);
            }
        }
    }
    shown
}

/// Shown in a chat whose worktree was gone. The agent hears it too.
pub const REMADE: &str =
    "this chat's worktree was gone, so the agent goes on in a new one; files may differ";

/// The worktree of `target`'s agent if it runs, or nothing if it ended and
/// left a saved chat. Blocks on the daemon.
pub fn find(target: &Target) -> Result<Option<PathBuf>, String> {
    let problem = match locate(target) {
        Ok(worktree) => return Ok(Some(worktree)),
        Err(problem) => problem,
    };
    let listed = call(target, "chat/list", json!({})).unwrap_or_default();
    let mut chats = listed["chats"].as_array().into_iter().flatten();
    if chats.any(|chat| chat["id"] == *target.id) {
        Ok(None)
    } else {
        Err(problem)
    }
}

/// Where the saved chat of `target` opens, also when its worktree is gone:
/// its agent makes that again once it starts. Blocks on the daemon.
pub fn place(target: &Target) -> Result<PathBuf, String> {
    let found = call(target, "chat/place", json!({})).map_err(|err| err.to_string())?;
    let place = found["worktree"].as_str();
    place
        .map(PathBuf::from)
        .ok_or_else(|| format!("{}: the daemon does not say where its chat is", target.id))
}

/// Starts the agent of `target`'s saved chat again. `true` when its worktree
/// was gone, so it works in a new one. Blocks on the daemon.
pub fn start_again(target: &Target) -> Result<bool, ClientError> {
    let started = call(target, "chat/continue", json!({}))?;
    Ok(started["remade"] == true)
}

/// A name no other tab or test run has.
/// A tab gives it to the blocks it saves.
pub fn writer() -> String {
    format!("{:016x}", RandomState::new().hash_one(std::process::id()))
}

#[cfg(test)]
#[path = "chat_history_tests.rs"]
mod tests;
