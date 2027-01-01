//! `memory/waiting` and `memory/answer`: the user reads the notes that the
//! agents of a task wrote, changes them, and keeps them or leaves them out
//! (`docs/memory-design.md` §5, decision `0103`).
//!
//! A note the user changed passes the same checks as one of an agent. One
//! that doesn't goes on waiting, as it was.

use std::sync::Arc;

use collective::memory::proposals::EditedNote;
use collective::memory::store::{MemoryError, StoredNote};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_memory_propose::{COMMAND_START, MAX_WAITING, NOT_NOTED, place_of, plain};
use crate::agent_memory_search::AgentNotes;
use crate::agent_stats::now_ms;
use crate::project_memory::ProjectMemory;
use crate::supervisor::{INVALID_PARAMS, RpcResult, Supervisor, parse_params};
use crate::supervisor_agent::AgentIdParams;
use crate::supervisor_project_chat::is_project_chat;

const CLOSED: &str = "its agent is closed, so your change can't be checked. The note still waits";
const NOT_WAITING: &str = "it no longer waits";
pub(crate) const SAME_TITLE: &str = "a note with this title exists";
pub(crate) const NOT_WRITTEN: &str = "the memory can't be written now";

/// A note as the user reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteText {
    /// The note.
    pub id: String,
    /// The title.
    pub title: String,
    /// The text.
    pub text: String,
    /// Its places, each as `path` or `path symbol`.
    pub at: Vec<String>,
}

impl NoteText {
    pub(crate) fn of(note: &StoredNote) -> Self {
        let front = &note.frontmatter;
        Self {
            id: front.id.clone(),
            title: front.title.clone(),
            text: note.body.clone(),
            at: front.anchors.iter().map(place_of).collect(),
        }
    }

    /// The command that the note gives, if any.
    fn command(&self) -> Option<&str> {
        let first = self.text.lines().next()?;
        first.strip_prefix(COMMAND_START).map(str::trim)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Answer {
    /// What the user kept, as they left it.
    keep: Vec<NoteText>,
    /// The ids of those they left out.
    leave: Vec<String>,
}

impl AgentNotes {
    /// Checks what the user made of `old`, as if an agent had written it.
    pub(crate) fn edited(&self, old: &StoredNote, note: &NoteText) -> Result<EditedNote, String> {
        let task = self.task.get().ok_or(CLOSED)?;
        self.refuse_secrets(task, &json!(note))?;
        let body = plain(note.title.trim(), &note.text)?;
        let before = NoteText::of(old);
        if let Some(command) = note.command()
            && before.command() != Some(command)
        {
            self.passed(command)?;
        }
        let anchors = if note.at == before.at && note.title == before.title {
            old.frontmatter.anchors.clone()
        } else {
            self.new_places(&note.title, &note.at, note.command().is_some())?
        };
        Ok(EditedNote {
            title: note.title.trim().to_owned(),
            body,
            anchors,
        })
    }
}

/// The notes of one task, for the user.
struct Waiting<'a> {
    memory: &'a ProjectMemory,
    task: &'a str,
    /// What the task's agent has of the memory, while it runs.
    notes: Option<&'a AgentNotes>,
}

impl Waiting<'_> {
    fn all(&self) -> Vec<StoredNote> {
        let waiting = self.memory.with(|memory| {
            let waiting = memory.waiting(self.task).into_iter();
            Ok(waiting.cloned().collect())
        });
        waiting.unwrap_or_default()
    }

    /// Keeps `note` as the user left it, or says why not.
    fn keep(&self, note: &NoteText) -> Result<(), String> {
        let waiting = self.all();
        let old = waiting.iter().find(|old| old.frontmatter.id == note.id);
        let old = old.ok_or(NOT_WAITING)?;
        let edited = if NoteText::of(old) == *note {
            None
        } else {
            Some(self.notes.ok_or(CLOSED)?.edited(old, note)?)
        };
        let mut refused = None;
        let kept = self.memory.with(|memory| {
            let same = |other: &StoredNote| {
                let front = &other.frontmatter;
                let known = other.status.promoted || front.task.as_deref() == Some(self.task);
                known && front.id != note.id && front.title == note.title.trim()
            };
            if edited.is_some() && memory.notes().any(same) {
                refused = Some(SAME_TITLE.to_owned());
                return Ok(());
            }
            match memory.keep(now_ms(), self.task, &note.id, edited) {
                // What the user can put right.
                Err(MemoryError::Note(why)) => {
                    refused = Some(why.to_string());
                    Ok(())
                }
                Err(MemoryError::Unknown(_)) => {
                    refused = Some(NOT_WAITING.to_owned());
                    Ok(())
                }
                kept => kept,
            }
        });
        match (refused, kept) {
            (Some(why), _) => Err(why),
            (None, Some(())) => Ok(()),
            (None, None) => Err(NOT_WRITTEN.to_owned()),
        }
    }

    fn answer(&self, answer: &Answer) -> Value {
        let mut refused = Vec::new();
        let mut kept = Vec::new();
        for note in &answer.keep {
            match self.keep(note) {
                Ok(()) => kept.push(&note.id),
                Err(why) => {
                    let why = why.strip_prefix(NOT_NOTED).unwrap_or(&why);
                    refused.push(json!({ "id": note.id, "why": why }));
                }
            }
        }
        let gone = answer.leave.iter().filter(|id| {
            let gone = self
                .memory
                .with(|memory| memory.leave_out(now_ms(), self.task, id));
            gone.is_some()
        });
        let left_out = gone.count();
        json!({ "kept": kept, "refused": refused, "leftOut": left_out })
    }
}

impl Supervisor {
    /// Does `work` on the notes of the task in the chat of an agent. `none`
    /// when the project has no memory or the chat no task yet.
    fn on_waiting(
        &self,
        of: &AgentIdParams,
        none: Value,
        work: impl FnOnce(&Waiting<'_>) -> Value,
    ) -> RpcResult {
        let key = self.chat_key(of)?;
        let root = self.chat_root(&of.repo_path)?;
        let Some(memory) = self.memories.of(&root, &self.config.memory) else {
            return Ok(none);
        };
        let Some(capsule) = self.chats.capsule(&key) else {
            return Ok(none);
        };
        let notes = if is_project_chat(&of.id) {
            // Its agent ended with its answer.
            Some(Arc::new(
                self.notes_in_saved_files(Arc::clone(&memory), root),
            ))
        } else {
            let slot = self.agents.get(&root, &of.id);
            slot.and_then(|slot| slot.notes.clone())
        };
        Ok(work(&Waiting {
            memory: &memory,
            task: &capsule.task_id,
            notes: notes.as_deref(),
        }))
    }

    /// The notes that wait for the user in the task of an agent.
    pub(crate) fn handle_memory_waiting(&self, params: Value) -> RpcResult {
        let of: AgentIdParams = parse_params(params)?;
        self.on_waiting(&of, json!({ "notes": [] }), |waiting| {
            let notes: Vec<NoteText> = waiting.all().iter().map(NoteText::of).collect();
            json!({ "notes": notes })
        })
    }

    /// The user's answer to those notes.
    pub(crate) fn handle_memory_answer(&self, mut params: Value) -> RpcResult {
        let answer = params.get_mut("answer").map(Value::take);
        let answer = answer.unwrap_or_default();
        let answer: Answer = parse_params(answer)?;
        if answer.keep.len() + answer.leave.len() > MAX_WAITING {
            return Err((INVALID_PARAMS, "too many notes".to_owned()));
        }
        let of: AgentIdParams = parse_params(params)?;
        let none = json!({ "kept": [], "refused": [], "leftOut": 0 });
        let mut ids = None;
        let answered = self.on_waiting(&of, none, |waiting| {
            let answered = waiting.answer(&answer);
            let task = waiting.task;
            ids = waiting.memory.with(|memory| Ok(memory.written_in(task)));
            answered
        })?;
        if let Some(ids) = ids {
            self.capsule_has_notes(&self.chat_key(&of)?, ids);
        }
        Ok(answered)
    }
}

#[cfg(test)]
#[path = "agent_memory_answer_tests.rs"]
mod tests;
