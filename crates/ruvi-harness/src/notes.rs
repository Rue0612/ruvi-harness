//! The notes that a chat's agent wrote for the next ones, until the user
//! answers (`docs/memory-design.md` §5, decision `0103`): one line in the
//! chat, which opens them as text to change, keep or leave out, in a review
//! of Ruvi that shows a list (Ruvi decision 0118).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::agent_memory_answer::NoteText;
use ruvi_plugin_sdk::protocol::ChatBlockKind;
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents_map_cards::count;
use crate::chat::Target;
use crate::chat_feed::{Feed, Opens};
use crate::chat_output::{self, clean};
use crate::daemon::DaemonClient;
use crate::notes_review::{NoteFiles, focus, left_out, take};
use crate::notes_text::from_text;
use crate::outcome::Agent;

/// What the review's tab is called, with the agent.
const TITLE: &str = "Notes";
/// What one text of the review is called.
const NOTE: &str = "note";
/// Ends the line in the chat while notes wait.
const TO_LOOK_AT: &str = "to look at";
/// What the user owes an agent whose notes wait.
const LOOK: &str = "look at its notes";
/// In the project's chat, what the line says once a newer one waits.
const FURTHER_DOWN: &str = "More notes wait further down";

/// What `memory/waiting` answers.
#[derive(Debug, Deserialize)]
struct Waiting {
    notes: Vec<NoteText>,
}

/// What `memory/answer` answers.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answered {
    kept: Vec<String>,
    refused: Vec<Refused>,
    left_out: usize,
}

#[derive(Debug, Deserialize)]
struct Refused {
    id: String,
    why: String,
}

/// The notes of an agent, open in a review.
struct Open {
    review: u64,
    file: PathBuf,
    /// As the daemon has them, in the order shown.
    notes: Vec<NoteText>,
    /// As they opened, with what the user wrote before.
    shown: Vec<NoteText>,
}

/// The line of an agent's notes in its chat.
struct Line {
    target: Target,
    feed: Feed,
    block: u64,
    /// How many notes it counts.
    waiting: usize,
    open: Option<Open>,
    /// What the user wrote in notes that were refused, by id, for when they
    /// open again.
    written: BTreeMap<String, NoteText>,
}

/// The notes that wait for the user, by agent.
#[derive(Clone, Default)]
pub(crate) struct Notes {
    lines: Arc<Mutex<HashMap<Agent, Line>>>,
    /// Where the open ones are.
    pub(crate) files: NoteFiles,
    /// One at a time, so that two keys don't open two reviews.
    opening: Arc<tokio::sync::Mutex<()>>,
}

/// Asks the daemon of `target`.
async fn ask(target: &Target, method: &'static str, mut params: Value) -> Result<Value, String> {
    params["repoPath"] = json!(target.project_root);
    params["id"] = json!(target.id);
    let client = DaemonClient::new(&target.socket);
    let asked = tokio::task::spawn_blocking(move || client.call(method, &params));
    let answer = asked.await.map_err(|err| err.to_string())?;
    answer.map_err(|err| err.to_string())
}

async fn waiting(target: &Target) -> Result<Vec<NoteText>, String> {
    let answer = ask(target, "memory/waiting", json!({})).await?;
    let waiting: Waiting = serde_json::from_value(answer).map_err(|err| err.to_string())?;
    Ok(waiting.notes)
}

fn agent_of(target: &Target) -> Agent {
    (target.project_root.clone(), target.id.clone())
}

impl Notes {
    fn lock(&self) -> MutexGuard<'_, HashMap<Agent, Line>> {
        // A panic while holding the lock leaves the lines usable.
        self.lines.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The agents whose notes wait, and what the user can do.
    pub(crate) fn needs(&self) -> Vec<(Agent, String)> {
        let lines = self.lock();
        lines.keys().map(|a| (a.clone(), LOOK.to_owned())).collect()
    }

    /// [`Self::look`], while the chat goes on.
    pub(crate) fn look_aside(&self, target: &Target, feed: &Feed) {
        let (notes, target, feed) = (self.clone(), target.clone(), feed.clone());
        tokio::spawn(async move { notes.look(&target, &feed).await });
    }

    /// Says in `feed`, the chat of `target`, how many notes wait.
    async fn look(&self, target: &Target, feed: &Feed) {
        match waiting(target).await {
            Ok(notes) => self.show(target, feed, notes.len()),
            Err(why) => eprintln!("ruvi-harness: the notes of {}: {why}", target.id),
        }
    }

    fn show(&self, target: &Target, feed: &Feed, waiting: usize) {
        let mut lines = self.lock();
        let agent = agent_of(target);
        if waiting == 0 {
            if let Some(line) = lines.remove(&agent) {
                // They went without an answer here, such as a yes in
                // another Ruvi.
                line.feed.update(line.block, "No notes wait any more");
                line.feed.settle(line.block);
            }
            return;
        }
        let text = format!("{} {TO_LOOK_AT}", count(waiting, NOTE));
        match lines.get_mut(&agent) {
            // That chat never ends: a line far up would not be seen.
            Some(line)
                if line.feed.tab() == feed.tab()
                    && target.is_project()
                    && line.waiting < waiting =>
            {
                let old = line.block;
                line.block = feed.wait(ChatBlockKind::Notice, &text, Some(Opens::Notes));
                line.waiting = waiting;
                feed.update(old, FURTHER_DOWN);
                feed.settle(old);
            }
            Some(line) if line.feed.tab() == feed.tab() => {
                line.waiting = waiting;
                feed.update(line.block, &text);
            }
            Some(line) => {
                line.waiting = waiting;
                line.block = new_line(feed, &text);
                line.feed = feed.clone();
            }
            None => {
                let line = Line {
                    target: target.clone(),
                    feed: feed.clone(),
                    block: new_line(feed, &text),
                    waiting,
                    open: None,
                    written: BTreeMap::new(),
                };
                lines.insert(agent, line);
            }
        }
    }

    /// Opens the notes of `target` in their review, or goes there.
    pub(crate) async fn open(&self, host: &Host, target: &Target) -> Result<(), String> {
        let _one = self.opening.lock().await;
        let agent = agent_of(target);
        let open = |notes: &Self| Some(notes.lock().get(&agent)?.open.as_ref()?.review);
        if let Some(review) = open(self) {
            return focus(host, review).await;
        }
        let notes = waiting(target).await?;
        if notes.is_empty() {
            return Err("no notes wait any more".to_owned());
        }
        let shown: Vec<NoteText> = {
            let lines = self.lock();
            let written = lines.get(&agent).map(|line| &line.written);
            let mut shown = notes.clone();
            for note in &mut shown {
                if let Some(as_left) = written.and_then(|written| written.get(&note.id)) {
                    note.clone_from(as_left);
                }
            }
            shown
        };
        let title = format!("{TITLE} {}", chat_output::name(&target.id));
        let (review, file) = self.files.propose(host, (&title, NOTE), &shown).await?;
        let open = Open {
            review,
            file,
            notes,
            shown,
        };
        if let Some(line) = self.lock().get_mut(&agent) {
            line.open = Some(open);
        }
        focus(host, review).await
    }

    /// Takes a `review/resolved`. Returns whether it was about notes.
    pub(crate) fn resolved(&self, params: &Value) -> bool {
        let Some(review) = params["review"].as_u64() else {
            return false;
        };
        let mut lines = self.lock();
        let its = |line: &&mut Line| line.open.as_ref().is_some_and(|open| open.review == review);
        let Some(line) = lines.values_mut().find(its) else {
            return false;
        };
        let Some(open) = line.open.take() else {
            return false;
        };
        let (this, target, feed) = (self.clone(), line.target.clone(), line.feed.clone());
        drop(lines);
        let left_out = left_out(params);
        tokio::spawn(async move { this.answer(&target, &feed, &open, &left_out).await });
        true
    }

    /// Sends the user's answers and says in the chat what came of them.
    async fn answer(&self, target: &Target, feed: &Feed, open: &Open, left_out: &BTreeSet<usize>) {
        let text = match take(&open.file) {
            Ok(text) => text,
            Err(err) => return note(feed, &format!("Your answer was not read: {err}")),
        };
        let kept = from_text(&text, &open.notes, &open.shown);
        let leave = left_out.iter().filter_map(|at| open.notes.get(*at));
        let leave: Vec<&str> = leave.map(|note| note.id.as_str()).collect();
        if kept.is_empty() && leave.is_empty() {
            return;
        }
        let answer = json!({ "answer": { "keep": kept, "leave": leave } });
        let answered = ask(target, "memory/answer", answer).await;
        let answered = answered.and_then(|answer| {
            serde_json::from_value::<Answered>(answer).map_err(|err| err.to_string())
        });
        let answered = match answered {
            Ok(answered) => answered,
            Err(why) => {
                self.remember(target, kept);
                return note(feed, &format!("Your answer did not arrive: {why}"));
            }
        };
        if let Some(line) = self.lock().remove(&agent_of(target)) {
            line.feed.update(line.block, &told(&answered, &kept));
            line.feed.settle(line.block);
        }
        // Those that still wait have a line of their own.
        self.look(target, feed).await;
        let refused = |note: &NoteText| answered.refused.iter().any(|r| r.id == note.id);
        self.remember(target, kept.into_iter().filter(refused).collect());
    }

    /// Keeps what the user wrote for the next time the notes open.
    fn remember(&self, target: &Target, notes: Vec<NoteText>) {
        if let Some(line) = self.lock().get_mut(&agent_of(target)) {
            let notes = notes.into_iter().map(|note| (note.id.clone(), note));
            line.written.extend(notes);
        }
    }
}

/// The line `text` in `feed`, which waits for the user. One that the saved
/// chat has from before is used again.
fn new_line(feed: &Feed, text: &str) -> u64 {
    let old = feed.settled_with(TO_LOOK_AT).pop();
    let old = old.and_then(|(block, _)| feed.wait_again(&feed.origin(block)?, Opens::Notes));
    match old {
        Some(block) => {
            feed.update(block, text);
            block
        }
        None => feed.wait(ChatBlockKind::Notice, text, Some(Opens::Notes)),
    }
}

fn note(feed: &Feed, text: &str) {
    feed.show(chat_output::note("notes", text));
}

/// What came of the answer, in the place of the line.
fn told(answered: &Answered, kept: &[NoteText]) -> String {
    let mut told = Vec::new();
    let its = |id: &str| kept.iter().find(|note| note.id == id);
    if !answered.kept.is_empty() {
        let all = count(answered.kept.len(), NOTE);
        told.push(format!("✓ {all} kept for the next agents"));
        let titles = answered.kept.iter().filter_map(|id| its(id));
        told.extend(titles.map(|note| clean(&note.title)));
    }
    if answered.left_out > 0 {
        told.push(format!("{} left out", count(answered.left_out, NOTE)));
    }
    for refused in &answered.refused {
        let title = its(&refused.id).map_or("", |note| &note.title);
        told.push(format!(
            "Not kept: {}: {}",
            clean(title),
            clean(&refused.why)
        ));
    }
    told.join("\n")
}

#[cfg(test)]
#[path = "notes_tests.rs"]
mod tests;
