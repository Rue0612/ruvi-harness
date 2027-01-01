//! A kept note open as text, for the user to change (decision 0103): in the
//! review that also shows the notes that wait.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::agent_memory_answer::NoteText;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::models_view::ask;
use crate::notes_review::{NoteFiles, focus, left_out, take};
use crate::notes_text::from_text;
use crate::notes_view::Project;

/// What the review's tab is called.
const TITLE: &str = "Note";
/// What the user keeps or leaves out there: the note itself stays either way.
const CHANGE: &str = "change";

/// A note that is open as text.
struct Open {
    review: u64,
    file: PathBuf,
    of: Project,
    /// As the daemon has it.
    note: NoteText,
    /// As it opened, with what the user wrote before.
    shown: NoteText,
}

/// What came of a note that was open.
pub(crate) struct Changed {
    pub(crate) of: Project,
    /// Its id now.
    pub(crate) id: String,
    /// What the user is told, and whether it is good news. `None` when the
    /// user changed nothing.
    pub(crate) told: Option<Result<String, String>>,
}

/// The notes that are open as text.
#[derive(Clone, Default)]
pub(crate) struct Edits {
    open: Arc<Mutex<Vec<Open>>>,
    /// What the user wrote in notes that were refused, by project and id, for
    /// when they open again.
    written: Arc<Mutex<BTreeMap<(PathBuf, String), NoteText>>>,
    /// One at a time, so that two keys don't open two reviews.
    opening: Arc<tokio::sync::Mutex<()>>,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while holding the lock leaves the state usable.
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Edits {
    /// Opens `note` of the project `of`, or goes to it.
    pub(crate) async fn open(
        &self,
        host: &Host,
        files: &NoteFiles,
        of: Project,
        note: NoteText,
    ) -> Result<(), String> {
        let _one = self.opening.lock().await;
        let its = |open: &&Open| open.note.id == note.id && open.of.root == of.root;
        let review = lock(&self.open).iter().find(its).map(|open| open.review);
        if let Some(review) = review {
            return focus(host, review).await;
        }
        let key = (of.root.clone(), note.id.clone());
        let shown = lock(&self.written).get(&key).cloned();
        let shown = shown.unwrap_or_else(|| note.clone());
        let notes = std::slice::from_ref(&shown);
        let (review, file) = files.propose(host, (TITLE, CHANGE), notes).await?;
        lock(&self.open).push(Open {
            review,
            file,
            of,
            note,
            shown,
        });
        focus(host, review).await
    }

    /// Takes a `review/resolved`: what to send with [`Finished::send`], when
    /// it was about a note that was open here.
    pub(crate) fn resolved(&self, params: &Value) -> Option<Finished> {
        let review = params["review"].as_u64()?;
        let mut all = lock(&self.open);
        let at = all.iter().position(|open| open.review == review)?;
        Some(Finished {
            edits: self.clone(),
            open: all.remove(at),
            left: !left_out(params).is_empty(),
        })
    }
}

/// A note whose review is over.
pub(crate) struct Finished {
    edits: Edits,
    open: Open,
    /// The user left out what they wrote.
    left: bool,
}

impl Finished {
    /// Has the daemon change the note. Returns `told: None` when the user
    /// changed nothing, so the Notes window still comes back on that note.
    pub(crate) async fn send(self) -> Changed {
        let Open {
            file,
            of,
            note,
            shown,
            ..
        } = self.open;
        let key = (of.root.clone(), note.id.clone());
        let written = match take(&file) {
            Ok(text) => {
                let notes = std::slice::from_ref(&note);
                from_text(&text, notes, &[shown]).pop()
            }
            Err(why) => {
                let told = Some(Err(format!("The note was not read: {why}")));
                let id = note.id;
                return Changed { of, id, told };
            }
        };
        let written = written.filter(|written| !self.left && *written != note);
        let Some(written) = written else {
            lock(&self.edits.written).remove(&key);
            return Changed {
                of,
                id: note.id,
                told: None,
            };
        };
        let params = json!({ "repoPath": of.root, "note": written });
        let answer = ask(&of.socket, "memory/change", params).await;
        let new = answer.and_then(|answer| match answer["id"].as_str() {
            Some(id) => Ok(id.to_owned()),
            None => Err(answer["refused"].as_str().unwrap_or("no answer").to_owned()),
        });
        let mut kept = lock(&self.edits.written);
        let (id, told) = match new {
            Ok(id) => {
                kept.remove(&key);
                (id, Ok("The note is changed".to_owned()))
            }
            Err(why) => {
                kept.insert(key, written);
                let why = format!("The note stays as it was: {why}. Your text is still there");
                (note.id, Err(why))
            }
        };
        drop(kept);
        Changed {
            of,
            id,
            told: Some(told),
        }
    }
}
