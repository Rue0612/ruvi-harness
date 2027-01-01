//! The window of the notes that a project keeps for its agents (decision
//! `0103`), opened from the home: their titles, and under them the text of the
//! one the cursor is on.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use ruvi_harnessd::agent_memory_kept::KeptNote;
use ruvi_harnessd::config::KeysConfig;
use ruvi_harnessd::hidden_chars::show_hidden;
use ruvi_plugin_sdk::protocol::{
    Level, Style, UiFieldSubmitParams, UiKeyParams, UiOpenResult, UiUpdateParams, View, ViewField,
    ViewId, ViewKind, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::chats_view::now;
use crate::daemon::Daemon;
use crate::mode::{span, view_key};
use crate::models_view::ask;
use crate::notes_delete::Question;
use crate::notes_edit::{Changed, Edits};
use crate::notes_review::NoteFiles;
use crate::notes_view_rows::{details, has, titles, whole};
use crate::singleton_float::{self, FloatState};

/// What the menu sends for its line.
pub const NOTES: &str = "notes";
const TITLE: &str = "Notes of this project";
const WHOLE_TITLE: &str = "Note";
const NONE_YET: &str = "No notes yet. Agents write them while they work, and you say which stay.";
const NONE_FOUND: &str = "No note has these words.";
const LABEL: &str = "Words to look for";
/// What the window sends for its keys.
const READ: &str = "read";
const BACK: &str = "back";
const EDIT: &str = "edit";
const DELETE: &str = "delete";
const FIND: &str = "find";
const ALL: &str = "all";
const DELETE_SEVERAL: &str = "delete-several";
const NO_AGENTS: &str = "No agent wrote any of these notes";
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
    /// The note that is read whole, in the place of the list.
    whole: Option<KeptNote>,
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
        self.whole
            .as_ref()
            .map_or_else(|| self.list(), |note| self.page(note))
    }

    /// All of `note`.
    fn page(&self, note: &KeptNote) -> View {
        View {
            kind: ViewKind::Float,
            title: Some(WHOLE_TITLE.to_owned()),
            lines: whole(note, now()),
            width: Some(WIDTH),
            height: Some(HEIGHT),
            keys: vec![view_key(&self.of.keys.back, BACK, "back")],
            ..View::default()
        }
    }

    fn list(&self) -> View {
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
            shown.push(view_key(&keys.delete_notes, DELETE_SEVERAL, "several"));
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
            selectable: Some((first..first + found.len()).collect()),
            // While the user writes, the room is for the titles.
            details: if self.asks {
                Vec::new()
            } else {
                details(&found, first)
            },
            keys: shown,
            ..View::default()
        }
    }

    /// The note on `line` of the window.
    fn note(&self, line: Option<usize>) -> Option<&KeptNote> {
        let at = line?.checked_sub(self.first())?;
        self.found().get(at).copied()
    }
}

impl FloatState for Open {
    fn view_id(&self) -> ViewId {
        ViewId(self.view)
    }

    fn set_view_id(&mut self, id: ViewId) {
        self.view = id.0;
    }

    fn cols(&self) -> Option<u16> {
        self.cols
    }

    fn set_cols(&mut self, cols: Option<u16>) {
        self.cols = cols;
    }

    fn render(&mut self) -> View {
        self.view()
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
        singleton_float::lock(&self.open)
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
        let open = Open {
            view: 0,
            cols: None,
            of,
            notes,
            words: String::new(),
            asks: false,
            goes_to: note,
            whole: None,
            busy: false,
        };
        if let Some((view, cols)) = singleton_float::show(&self.open, host, open).await {
            singleton_float::lay_out(&self.open, host, view, cols);
        }
    }

    /// Takes a `ui/resized`.
    pub fn resized(&self, host: &Host, params: &Value) {
        singleton_float::resized(&self.open, host, params);
    }

    /// Takes a `ui/key`. `false` when it isn't of this window.
    pub fn key(&self, host: &Host, params: &Value) -> bool {
        let Ok(UiKeyParams {
            view, action, line, ..
        }) = UiKeyParams::deserialize(params)
        else {
            return false;
        };
        let view = view.0;
        let asked = self.on(view, |open| {
            if open.busy {
                return None;
            }
            if open.whole.is_some() {
                // Its lines are no titles.
                open.busy = action == BACK;
                return open.busy.then(|| (open.of.clone(), None, None));
            }
            let note = open.note(line).cloned();
            open.goes_to = note.as_ref().map(|note| note.note.id.clone());
            match action.as_str() {
                FIND | ALL => {
                    open.words.clear();
                    open.asks = action == FIND;
                }
                READ | EDIT | DELETE | DELETE_SEVERAL if note.is_some() => {}
                _ => return None,
            }
            open.busy = true;
            let question = note.as_ref().and_then(|note| match action.as_str() {
                DELETE => Some(Question::one(note)),
                DELETE_SEVERAL => Question::several(note, &open.notes),
                _ => None,
            });
            Some((open.of.clone(), note, question))
        });
        let Some(asked) = asked else {
            return false;
        };
        let Some((of, note, question)) = asked else {
            return true;
        };
        let (this, host) = (self.clone(), host.clone());
        tokio::spawn(async move {
            match (action.as_str(), note) {
                (READ | BACK, whole) => this.turn(&host, view, whole).await,
                (EDIT, Some(note)) => this.edit(&host, view, of, note).await,
                (DELETE | DELETE_SEVERAL, _) => this.delete(&host, view, &of, question).await,
                _ => this.draw(&host, view).await,
            }
        });
        true
    }

    /// Shows all of `whole` in the place of the list, or the list again. In a
    /// new window, since Ruvi keeps how far down the old one was.
    async fn turn(&self, host: &Host, view: u64, whole: Option<KeptNote>) {
        let shown = self.on(view, |open| match &whole {
            Some(note) => open.page(note),
            None => open.list(),
        });
        let Some(shown) = shown else {
            return;
        };
        let opened = host
            .request::<_, UiOpenResult>(methods::UI_OPEN, &shown)
            .await;
        let (next, cols) = match opened {
            Ok(UiOpenResult { view, cols, .. }) => (view, cols),
            Err(err) => {
                tell(host, Level::Error, err.message).await;
                self.on(view, |open| open.busy = false);
                return;
            }
        };
        let turned = self.on(view, |open| {
            open.view = next.0;
            open.whole = whole;
            open.busy = false;
        });
        // The user closed the old one meanwhile, so nobody waits for this one.
        let gone = turned.map_or(next, |()| ViewId(view));
        singleton_float::close(host, gone).await;
        if let Some(cols) = cols {
            singleton_float::lay_out(&self.open, host, next, cols);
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
        singleton_float::close(host, ViewId(view)).await;
    }

    /// Takes a `review/resolved`. Returns whether it was about a note that
    /// opened here. The window then comes back, on that note.
    pub(crate) fn resolved(&self, host: &Host, params: &Value) -> bool {
        let Some(finished) = self.edits.resolved(params) else {
            return false;
        };
        let (this, host) = (self.clone(), host.clone());
        tokio::spawn(async move {
            let Changed { of, id, told } = finished.send().await;
            this.show(&host, of, Some(id)).await;
            match told {
                Some(Ok(told)) => tell(&host, Level::Info, told).await,
                Some(Err(why)) => tell(&host, Level::Warn, why).await,
                None => {}
            }
        });
        true
    }

    /// Deletes what the user says yes to.
    async fn delete(&self, host: &Host, view: u64, of: &Project, question: Option<Question>) {
        let Some(question) = question else {
            tell(host, Level::Info, NO_AGENTS.to_owned()).await;
            return self.draw(host, view).await;
        };
        let notes = question.ask(host).await;
        if !notes.is_empty()
            && let Err(why) = self.forget(view, of, &notes).await
        {
            tell(host, Level::Error, format!("Not every note is gone: {why}")).await;
        }
        self.draw(host, view).await;
    }

    async fn forget(&self, view: u64, of: &Project, ids: &[String]) -> Result<(), String> {
        let params = json!({ "repoPath": of.root, "ids": ids });
        let gone = ask(&of.socket, "memory/forget", params).await?;
        let all = gone["forgotten"].as_array().map(Vec::len) == Some(ids.len());
        let notes = fetch(of).await?;
        self.on(view, |open| {
            // The cursor stays on its line, where the next note is now.
            open.goes_to = None;
            open.notes = notes;
        });
        if all {
            return Ok(());
        }
        Err("the memory can't be written now".to_owned())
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

    /// Takes a `ui/closed`. Whether it was this window.
    pub fn closed(&self, params: &Value) -> bool {
        singleton_float::closed(&self.open, params).is_some()
    }
}

async fn tell(host: &Host, level: Level, message: String) {
    crate::plugin::show(host, true, level, message).await;
}

#[cfg(test)]
#[path = "notes_view_tests.rs"]
mod tests;
