//! The window of the notes that a project keeps for its agents (decision
//! `0103`), opened from the home: their titles, and under them the text of the
//! one the cursor is on.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::agent_confirm::DIALOG_MESSAGE_LIMIT;
use ruvi_harnessd::agent_memory_kept::KeptNote;
use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::config::KeysConfig;
use ruvi_harnessd::hidden_chars::show_hidden;
use ruvi_plugin_sdk::protocol::{
    ConfirmChoice, ConfirmKind, Level, Style, UiConfirmParams, UiConfirmResult,
    UiFieldSubmitParams, UiKeyParams, UiOpenResult, UiResizedParams, UiUpdateParams, View,
    ViewField, ViewId, ViewKind, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::chats_view::now;
use crate::daemon::Daemon;
use crate::mode::{span, view_key};
use crate::models_view::ask;
use crate::notes_edit::{Changed, Edits};
use crate::notes_review::NoteFiles;
use crate::notes_view_rows::{details, has, reader, titles};

/// What the menu sends for its line.
pub const NOTES: &str = "notes";
const TITLE: &str = "Notes of this project";
const READER_TITLE: &str = "Note";
const NONE_YET: &str = "No notes yet. Agents write them while they work, and you say which stay.";
const NONE_FOUND: &str = "No note has these words.";
const LABEL: &str = "Words to look for";
/// What the window sends for its keys.
const READ: &str = "read";
const EDIT: &str = "edit";
const DELETE: &str = "delete";
const FIND: &str = "find";
const ALL: &str = "all";
const KEEP: &str = "keep";
/// Why some notes don't open as text.
const OWN: &str = "The harness wrote this note from a test run. You can only delete it";
const STOPPED: &str = "The agent that wrote this note broke a rule. You can only delete it";
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 80;
const HEIGHT: u8 = 80;

/// Whose notes a window has.
#[derive(Clone, Debug)]
pub(crate) struct Project {
    pub(crate) root: PathBuf,
    pub(crate) socket: Daemon,
    pub(crate) keys: KeysConfig,
}

#[derive(Deserialize)]
struct List {
    notes: Vec<KeptNote>,
}

async fn fetch(of: &Project) -> Result<Vec<KeptNote>, String> {
    let answer = ask(&of.socket, "memory/notes", json!({ "repoPath": of.root })).await?;
    let list = serde_json::from_value::<List>(answer).map_err(|err| err.to_string())?;
    Ok(list.notes)
}

struct Open {
    view: u64,
    /// Stacked read-only view of a single note, while it is open.
    reader: Option<u64>,
    /// The columns of the window, when Ruvi says them.
    cols: Option<u16>,
    of: Project,
    notes: Vec<KeptNote>,
    /// The words that every note shown has.
    words: String,
    /// The field for other words is there.
    asks: bool,
    /// The note the cursor goes to when the window is drawn next.
    goes_to: Option<String>,
    /// Ruvi may still show the lines from before, so no key counts.
    busy: bool,
}

impl Open {
    fn found(&self) -> Vec<&KeptNote> {
        let notes = self.notes.iter();
        notes.filter(|note| has(note, &self.words)).collect()
    }

    /// The line of the first title.
    fn first(&self) -> usize {
        match (self.asks, self.words.is_empty()) {
            // An empty line below the field.
            (true, _) => 1,
            (false, true) => 0,
            // What was looked for, and an empty line.
            (false, false) => 2,
        }
    }

    fn view(&self) -> View {
        let (found, first) = (self.found(), self.first());
        let mut lines = Vec::new();
        if self.asks {
            lines.push(Vec::new());
        } else if !self.words.is_empty() {
            let of = format!("  {} of {}", found.len(), self.notes.len());
            let words = span(show_hidden(&self.words), Style::Accent);
            lines.extend([vec![words, span(of, Style::Muted)], Vec::new()]);
        }
        lines.extend(titles(&found, now(), self.cols));
        if found.is_empty() {
            let none = if self.notes.is_empty() {
                NONE_YET
            } else {
                NONE_FOUND
            };
            lines.push(vec![span(none, Style::Normal)]);
        }
        let keys = &self.of.keys;
        let mut shown = Vec::new();
        if !found.is_empty() {
            shown.push(view_key(&keys.read_note, READ, "read"));
            shown.push(view_key(&keys.edit_note, EDIT, "edit as text"));
            shown.push(view_key(&keys.delete_note, DELETE, "delete"));
        }
        if !self.notes.is_empty() {
            shown.push(view_key(&keys.find_note, FIND, "search"));
        }
        if !self.words.is_empty() {
            shown.push(view_key(&keys.back, ALL, "show all"));
        }
        let goes_to = self.goes_to.as_ref();
        let at = goes_to.and_then(|id| found.iter().position(|note| note.note.id == *id));
        View {
            kind: ViewKind::Float,
            title: Some(TITLE.to_owned()),
            lines,
            width: Some(WIDTH),
            height: Some(HEIGHT),
            list: true,
            field: self.asks.then(|| ViewField {
                label: LABEL.to_owned(),
                mask: None,
                at: Some(0),
            }),
            cursor: at.map(|at| first + at),
            copy: None,
            selectable: Some((first..first + found.len()).collect()),
            // While the user writes, the room is for the titles.
            details: if self.asks {
                Vec::new()
            } else {
                details(&found, first)
            },
            keys: shown,
        }
    }

    /// The note on `line` of the window.
    fn note(&self, line: Option<usize>) -> Option<&KeptNote> {
        let at = line?.checked_sub(self.first())?;
        self.found().get(at).copied()
    }
}

/// The question before `note` is deleted. No key says yes at once, and
/// closing it keeps the note.
fn question(note: &KeptNote) -> UiConfirmParams {
    let title = show_hidden(&note.note.title);
    let choice = |id: &str, label: &str, shortcut| ConfirmChoice {
        id: id.to_owned(),
        label: label.to_owned(),
        shortcut,
    };
    UiConfirmParams {
        title: "Delete this note?".to_owned(),
        message: cut_chars(
            &format!("{title}\n\nNo agent gets it any more."),
            DIALOG_MESSAGE_LIMIT,
        ),
        choices: vec![
            choice(KEEP, "Keep it", Some('k')),
            choice(DELETE, "Delete", None),
        ],
        kind: ConfirmKind::Danger,
        cancel_id: Some(KEEP.to_owned()),
        default_id: Some(KEEP.to_owned()),
        approve_id: None,
        chat: None,
    }
}

/// The window, when it is open.
#[derive(Clone, Default)]
pub struct NotesView {
    open: Arc<Mutex<Option<Open>>>,
    edits: Edits,
    /// Where notes are while they are open as text.
    pub(crate) files: NoteFiles,
}

impl NotesView {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Does `work` on the window `view`, while it is open.
    fn on<T>(&self, view: u64, work: impl FnOnce(&mut Open) -> T) -> Option<T> {
        let mut open = self.lock();
        open.as_mut().filter(|open| open.view == view).map(work)
    }

    /// Opens the window for the project `of`, with the cursor on `note`.
    pub(crate) async fn show(&self, host: &Host, of: Project, note: Option<String>) {
        let notes = match fetch(&of).await {
            Ok(notes) => notes,
            Err(problem) => return tell(host, Level::Error, problem).await,
        };
        let mut open = Open {
            view: 0,
            reader: None,
            cols: None,
            of,
            notes,
            words: String::new(),
            asks: false,
            goes_to: note,
            busy: false,
        };
        let shown = open.view();
        let opened = host.request::<_, UiOpenResult>(methods::UI_OPEN, &shown);
        match opened.await {
            Ok(UiOpenResult { view, cols, .. }) => {
                open.view = view.0;
                *self.lock() = Some(open);
                if let Some(cols) = cols {
                    self.lay_out(host, view.0, cols);
                }
            }
            Err(err) => tell(host, Level::Error, err.message).await,
        }
    }

    /// Takes a `ui/resized`.
    pub fn resized(&self, host: &Host, params: &Value) {
        if let Ok(params) = UiResizedParams::deserialize(params) {
            self.lay_out(host, params.view.0, params.cols);
        }
    }

    /// Draws the window again for `cols` columns, when `view` is its own and
    /// that changes a line.
    fn lay_out(&self, host: &Host, view: u64, cols: u16) {
        let changes = self.on(view, |open| {
            let before = open.view().lines;
            open.cols = Some(cols);
            open.view().lines != before
        });
        if changes == Some(true) {
            let (this, host) = (self.clone(), host.clone());
            tokio::spawn(async move { this.draw(&host, view).await });
        }
    }

    /// Takes a `ui/key`. `false` when it isn't of this window.
    pub fn key(&self, host: &Host, params: &Value) -> bool {
        let Ok(UiKeyParams { view, action, line }) = UiKeyParams::deserialize(params) else {
            return false;
        };
        let view = view.0;
        let asked = self.on(view, |open| {
            if open.busy {
                return None;
            }
            let note = open.note(line).cloned();
            open.goes_to = note.as_ref().map(|note| note.note.id.clone());
            match action.as_str() {
                FIND | ALL => {
                    open.words.clear();
                    open.asks = action == FIND;
                }
                READ if note.is_some() && open.reader.is_none() => {}
                EDIT | DELETE if note.is_some() => {}
                _ => return None,
            }
            open.busy = true;
            Some((open.of.clone(), note))
        });
        let Some(asked) = asked else {
            return false;
        };
        let Some((of, note)) = asked else {
            return true;
        };
        let (this, host) = (self.clone(), host.clone());
        tokio::spawn(async move {
            match (action.as_str(), note) {
                (READ, Some(note)) => this.read(&host, view, note).await,
                (EDIT, Some(note)) => this.edit(&host, view, of, note).await,
                (DELETE, Some(note)) => this.delete(&host, view, &of, &note).await,
                _ => this.draw(&host, view).await,
            }
        });
        true
    }

    /// Opens `note` in a stacked scrollable read-only window.
    async fn read(&self, host: &Host, view: u64, note: KeptNote) {
        let shown = View {
            kind: ViewKind::Float,
            title: Some(READER_TITLE.to_owned()),
            lines: reader(&note, now()),
            width: Some(WIDTH),
            height: Some(HEIGHT),
            list: false,
            field: None,
            cursor: None,
            copy: None,
            selectable: None,
            details: Vec::new(),
            keys: Vec::new(),
        };
        match host
            .request::<_, UiOpenResult>(methods::UI_OPEN, &shown)
            .await
        {
            Ok(UiOpenResult { view: reader, .. }) => {
                let kept = self.on(view, |open| {
                    open.reader = Some(reader.0);
                    open.busy = false;
                });
                if kept.is_none() {
                    let view = ViewRef { view: reader };
                    let _ = host.request::<_, Value>(methods::UI_CLOSE, &view).await;
                }
            }
            Err(err) => {
                tell(host, Level::Error, err.message).await;
                self.on(view, |open| open.busy = false);
            }
        }
    }

    /// Takes the text of the field. `false` when it isn't of this window.
    pub fn submitted(&self, host: &Host, params: &Value) -> bool {
        let Ok(UiFieldSubmitParams { view, text }) = UiFieldSubmitParams::deserialize(params)
        else {
            return false;
        };
        let taken = self.on(view.0, |open| {
            let takes = open.asks && !open.busy;
            if takes {
                text.trim().clone_into(&mut open.words);
                open.asks = false;
                open.busy = true;
            }
            takes
        });
        if taken == Some(true) {
            let (this, host) = (self.clone(), host.clone());
            tokio::spawn(async move { this.draw(&host, view.0).await });
        }
        taken.is_some()
    }

    /// Opens `note` as text, in the place of the window.
    async fn edit(&self, host: &Host, view: u64, of: Project, note: KeptNote) {
        let only_goes = match &note {
            note if note.quarantined => Some(STOPPED),
            note if note.agent.is_none() => Some(OWN),
            _ => None,
        };
        if let Some(why) = only_goes {
            tell(host, Level::Info, why.to_owned()).await;
            return self.draw(host, view).await;
        }
        let opened = self.edits.open(host, &self.files, of, note.note).await;
        if let Err(why) = opened {
            tell(host, Level::Error, format!("The note did not open: {why}")).await;
            return self.draw(host, view).await;
        }
        self.lock().take_if(|open| open.view == view);
        let view = ViewRef { view: ViewId(view) };
        let _ = host.request::<_, Value>(methods::UI_CLOSE, &view).await;
    }

    /// Takes a `review/resolved`. Returns whether it was about a note that
    /// opened here. The window then comes back, on that note.
    pub(crate) fn resolved(&self, host: &Host, params: &Value) -> bool {
        let Some(finished) = self.edits.resolved(params) else {
            return false;
        };
        let (this, host) = (self.clone(), host.clone());
        tokio::spawn(async move {
            let Some(Changed { of, id, told }) = finished.send().await else {
                return;
            };
            this.show(&host, of, Some(id)).await;
            match told {
                Ok(told) => tell(&host, Level::Info, told).await,
                Err(why) => tell(&host, Level::Warn, why).await,
            }
        });
        true
    }

    /// Deletes `note` when the user says yes.
    async fn delete(&self, host: &Host, view: u64, of: &Project, note: &KeptNote) {
        let answer = host
            .request::<_, UiConfirmResult>(methods::UI_CONFIRM, &question(note))
            .await;
        let yes = matches!(answer, Ok(result) if result.choice.as_deref() == Some(DELETE));
        if yes && let Err(why) = self.forget(view, of, &note.note.id).await {
            tell(
                host,
                Level::Error,
                format!("The note is still there: {why}"),
            )
            .await;
        }
        self.draw(host, view).await;
    }

    async fn forget(&self, view: u64, of: &Project, id: &str) -> Result<(), String> {
        let params = json!({ "repoPath": of.root, "ids": [id] });
        let gone = ask(&of.socket, "memory/forget", params).await?;
        if gone["forgotten"][0] != id {
            return Err("the memory can't be written now".to_owned());
        }
        let notes = fetch(of).await?;
        self.on(view, |open| {
            // The cursor stays on its line, where the next note is now.
            open.goes_to = None;
            open.notes = notes;
        });
        Ok(())
    }

    /// Draws the window `view` as it is now, while it is open. Then its keys
    /// count again.
    async fn draw(&self, host: &Host, view: u64) {
        let update = self.on(view, |open| UiUpdateParams {
            view: ViewId(view),
            content: open.view(),
        });
        if let Some(update) = update {
            let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
        }
        self.on(view, |open| open.busy = false);
    }

    /// Takes a `ui/closed`. Whether it was this window or its stacked reader.
    pub fn closed(&self, params: &Value) -> bool {
        let Ok(ViewRef { view }) = ViewRef::deserialize(params) else {
            return false;
        };
        let mut guard = self.lock();
        if let Some(open) = guard.as_mut()
            && open.reader == Some(view.0)
        {
            open.reader = None;
            return true;
        }
        guard.take_if(|open| open.view == view.0).is_some()
    }
}

async fn tell(host: &Host, level: Level, message: String) {
    crate::plugin::show(host, true, level, message).await;
}

#[cfg(test)]
#[path = "notes_view_tests.rs"]
mod tests;
