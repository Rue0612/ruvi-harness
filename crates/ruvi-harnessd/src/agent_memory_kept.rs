//! `memory/notes`, `memory/change` and `memory/forget`: the user reads the
//! notes that a project keeps for every agent, changes them, and deletes
//! those that should go (`docs/memory-design.md` §5, decision `0103`).
//!
//! A changed note passes the same checks as one of an agent, in the project's
//! files as they are saved now.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use collective::cartography::symbol::FileSymbols;
use collective::memory::provenance::Provenance;
use collective::memory::store::{Memory, MemoryError, StoredNote};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_memory_answer::{NOT_WRITTEN, NoteText, SAME_TITLE};
use crate::agent_memory_propose::NOT_NOTED;
use crate::agent_memory_search::{AgentNotes, NotesTask, TextSource};
use crate::agent_stats::now_ms;
use crate::agent_surgical::MAX_READ_BYTES;
use crate::agent_surgical_map::{MapFiles, MapQuery, MapSource};
use crate::git_reader::ObjectId;
use crate::project_memory::ProjectMemory;
use crate::supervisor::{RpcResult, Supervisor, parse_params};
use crate::worktrees::{SavedText, WorktreeStore};

const GONE: &str = "it is no longer kept";
const STOPPED: &str = "its agent did something it must not, so it can only be deleted";
const OWN: &str = "the harness wrote it from a test run, so it can only be deleted";

/// A note that is kept, as the user reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptNote {
    /// What it says.
    #[serde(flatten)]
    pub note: NoteText,
    /// The agent that wrote it. `None` when the harness did.
    pub agent: Option<String>,
    /// The chat that agent wrote it in. Names of agents are used again.
    pub chat: Option<String>,
    /// Unix milliseconds when it was written.
    pub at_ms: u64,
    /// No agent gets it, because its agent did something it must not.
    pub quarantined: bool,
    /// In how many days with work it is deleted, when it is quarantined and
    /// the user never said yes to it. Another one waits for the user.
    pub goes_in: Option<usize>,
}

impl KeptNote {
    fn of(memory: &Memory, note: &StoredNote) -> Self {
        let (agent, chat) = match &note.frontmatter.provenance {
            Provenance::Agent {
                agent_id,
                session_id,
            } => (Some(agent_id.clone()), Some(session_id.clone())),
            _ => (None, None),
        };
        Self {
            note: NoteText::of(note),
            agent,
            chat,
            at_ms: note.created_at_ms,
            quarantined: note.status.quarantined,
            goes_in: memory.days_to_answer(note),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProjectParams {
    repo_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ForgetParams {
    repo_path: PathBuf,
    /// The notes to delete.
    ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChangeParams {
    repo_path: PathBuf,
    /// The note as the user left it.
    note: NoteText,
}

/// The files of a project as they are on disk now, without what Git ignores.
#[derive(Clone, Debug)]
struct SavedFiles {
    supervisor: Supervisor,
    root: PathBuf,
    /// The commit that has them, once something asks.
    commit: Arc<OnceLock<String>>,
}

impl SavedFiles {
    fn at(&self) -> Result<(WorktreeStore, &str), String> {
        let store = WorktreeStore::open(&self.root, self.supervisor.collective.data_dir())
            .map_err(|err| err.to_string())?;
        if let Some(commit) = self.commit.get() {
            return Ok((store, commit));
        }
        let saved = self.supervisor.saved_start(&store);
        let saved = saved.map_err(|err| err.to_string())?;
        Ok((store, self.commit.get_or_init(|| saved)))
    }

    fn text(&self, path: &str) -> Result<String, String> {
        let (store, commit) = self.at()?;
        let text = store.text_at(commit, path, MAX_READ_BYTES.into());
        match text.map_err(|err| err.to_string())? {
            SavedText::Text(text) => Ok(text),
            SavedText::None => Err(format!("there is no file `{path}`")),
            SavedText::NotShown => Err(format!("`{path}` is a link or too large")),
        }
    }
}

impl MapSource for SavedFiles {
    fn files(&self, query: MapQuery<'_>) -> Result<MapFiles, String> {
        let (store, commit) = self.at()?;
        let commit = ObjectId::parse(commit).map_err(|err| err.to_string())?;
        let symbols = self.supervisor.symbols_at(&store.objects(), commit)?;
        let files = symbols.files.values();
        let files = files.filter(|file| query.matches(file.path())).cloned();
        Ok(MapFiles {
            files: files.collect(),
            unindexed: symbols.skipped.len(),
        })
    }

    fn files_at(&self, paths: &[&str]) -> Result<Vec<FileSymbols>, String> {
        let wanted: BTreeSet<&str> = paths.iter().copied().collect();
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let (store, commit) = self.at()?;
        let commit = ObjectId::parse(commit).map_err(|err| err.to_string())?;
        let symbols = self.supervisor.symbols_at(&store.objects(), commit)?;
        Ok(wanted
            .into_iter()
            .filter_map(|path| symbols.files.get(path).cloned())
            .collect())
    }
}

impl TextSource for SavedFiles {
    fn texts(&self, paths: &[&str]) -> Vec<Result<(String, String), String>> {
        let read = |path: &&str| Ok(((*path).to_owned(), self.text(path)?));
        paths.iter().map(read).collect()
    }
}

/// Puts `note` in the place of the one it was, after the checks of `notes`,
/// and returns its new id.
fn change(notes: &AgentNotes, note: &NoteText) -> Result<String, String> {
    let find = |id: &str| notes.memory.with(|memory| Ok(memory.note(id).cloned()));
    let old = find(&note.id).flatten().ok_or(GONE)?;
    if old.status.quarantined {
        return Err(STOPPED.to_owned());
    }
    if !matches!(old.frontmatter.provenance, Provenance::Agent { .. }) {
        return Err(OWN.to_owned());
    }
    if NoteText::of(&old) == *note {
        return Ok(note.id.clone());
    }
    let edited = notes.edited(&old, note)?;
    let changed = notes.memory.with(|memory| {
        let same = |other: &StoredNote| {
            let front = &other.frontmatter;
            other.status.promoted && front.id != note.id && front.title == edited.title
        };
        if memory.notes().any(same) {
            return Ok(Err(SAME_TITLE.to_owned()));
        }
        match memory.change(now_ms(), &note.id, edited) {
            Err(MemoryError::Note(why)) => Ok(Err(why.to_string())),
            Err(MemoryError::Unknown(_)) => Ok(Err(GONE.to_owned())),
            changed => changed.map(Ok),
        }
    });
    changed.unwrap_or_else(|| Err(NOT_WRITTEN.to_owned()))
}

fn kept(memory: &ProjectMemory) -> Vec<KeptNote> {
    let kept = memory.with(|memory| {
        let kept = memory.kept().into_iter();
        Ok(kept.map(|note| KeptNote::of(memory, note)).collect())
    });
    kept.unwrap_or_default()
}

/// Deletes the notes `ids`, and returns those that are gone. One that was gone
/// already counts too: the user wanted no more than that.
fn forget(memory: &ProjectMemory, ids: Vec<String>) -> Vec<String> {
    let gone = |id: &String| {
        let done = memory.with(|memory| match memory.forget(now_ms(), id) {
            Err(MemoryError::Unknown(_)) => Ok(memory.note(id).is_none()),
            done => done.map(|()| true),
        });
        done.unwrap_or(false)
    };
    ids.into_iter().filter(gone).collect()
}

impl Supervisor {
    /// The notes that the project keeps, newest first.
    pub(crate) fn handle_memory_notes(&self, params: Value) -> RpcResult {
        let of: ProjectParams = parse_params(params)?;
        let root = self.chat_root(&of.repo_path)?;
        let memory = self.memories.of(&root, &self.config.memory);
        let notes = memory.map_or_else(Vec::new, |memory| kept(&memory));
        Ok(json!({ "notes": notes }))
    }

    /// Changes a note: `id` is its new one, or `refused` says why not.
    pub(crate) fn handle_memory_change(&self, params: Value) -> RpcResult {
        let ChangeParams { repo_path, note } = parse_params(params)?;
        let root = self.chat_root(&repo_path)?;
        let Some(memory) = self.memories.of(&root, &self.config.memory) else {
            return Ok(json!({ "refused": GONE }));
        };
        let notes = self.notes_in_saved_files(memory, root);
        Ok(match change(&notes, &note) {
            Ok(id) => json!({ "id": id }),
            Err(why) => {
                let why = why.strip_prefix(NOT_NOTED).unwrap_or(&why);
                json!({ "refused": why })
            }
        })
    }

    /// What checks a note that the user changed when no agent runs: in the
    /// files of the project at `root` as they are saved now.
    pub(crate) fn notes_in_saved_files(
        &self,
        memory: Arc<ProjectMemory>,
        root: PathBuf,
    ) -> AgentNotes {
        let files = SavedFiles {
            supervisor: self.clone(),
            root,
            commit: Arc::default(),
        };
        let texts = Box::new(files.clone());
        let notes = AgentNotes::new(memory, Box::new(files), texts, String::new());
        // No agent's task: what no agent may write down has no list here, and
        // a secret is known by its form.
        let _ = notes.task.set(NotesTask {
            id: String::new(),
            secrets: Arc::default(),
        });
        notes
    }

    /// Deletes notes for good.
    pub(crate) fn handle_memory_forget(&self, params: Value) -> RpcResult {
        let of: ForgetParams = parse_params(params)?;
        let root = self.chat_root(&of.repo_path)?;
        let memory = self.memories.of(&root, &self.config.memory);
        let gone = memory.map_or_else(Vec::new, |memory| forget(&memory, of.ids));
        Ok(json!({ "forgotten": gone }))
    }
}

#[cfg(test)]
#[path = "agent_memory_kept_tests.rs"]
mod tests;
