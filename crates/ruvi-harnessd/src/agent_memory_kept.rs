//! `memory/notes` and `memory/forget`: the user reads the notes that a
//! project keeps for every agent, and deletes those that should go
//! (`docs/memory-design.md` §5, decision `0103`).

use std::path::PathBuf;

use collective::memory::provenance::Provenance;
use collective::memory::store::{MemoryError, StoredNote};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_memory_answer::NoteText;
use crate::agent_stats::now_ms;
use crate::project_memory::ProjectMemory;
use crate::supervisor::{RpcResult, Supervisor, parse_params};

/// A note that is kept, as the user reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptNote {
    /// What it says.
    #[serde(flatten)]
    pub note: NoteText,
    /// The agent that wrote it. `None` when the harness did.
    pub agent: Option<String>,
    /// Unix milliseconds when it was written.
    pub at_ms: u64,
    /// No agent gets it, because its agent did something it must not.
    pub quarantined: bool,
}

impl KeptNote {
    fn of(note: &StoredNote) -> Self {
        let agent = match &note.frontmatter.provenance {
            Provenance::Agent { agent_id, .. } => Some(agent_id.clone()),
            _ => None,
        };
        Self {
            note: NoteText::of(note),
            agent,
            at_ms: note.created_at_ms,
            quarantined: note.status.quarantined,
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

fn kept(memory: &ProjectMemory) -> Vec<KeptNote> {
    let kept = memory.with(|memory| {
        let kept = memory.kept().into_iter();
        Ok(kept.map(KeptNote::of).collect())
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
mod tests {
    use ruvi_harness_sandbox::ExecutionMode;

    use super::*;
    use crate::agent_memory_search::tests::{TASK, files, fixture, task};

    #[test]
    fn a_kept_note_is_read_and_deleted_and_a_waiting_one_is_neither() {
        let fx = fixture(Vec::new(), Ok(files(&["src/picker.rs"])));
        let _ = fx.notes.before(Some(task()), "Go".to_owned());
        for title in ["Search is called `picker` here", "How a version goes out"] {
            let note = json!({ "title": title, "text": "Look.", "at": ["docs/steps.md"] });
            fx.notes.propose(ExecutionMode::Build, &note).unwrap();
        }
        let memory = &fx.notes.memory;
        assert_eq!(kept(memory), []);
        let ids: Vec<String> = memory
            .with(|memory| {
                let waiting = memory.waiting(TASK).into_iter();
                let ids: Vec<_> = waiting.map(|note| note.frontmatter.id.clone()).collect();
                memory.keep(1, TASK, &ids[0], None)?;
                Ok(ids)
            })
            .unwrap();
        let notes = kept(memory);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].note.at, ["docs/steps.md"]);
        assert!(notes[0].agent.is_some() && !notes[0].quarantined);
        assert_eq!(json!(notes[0])["title"], notes[0].note.title);

        assert_eq!(forget(memory, ids.clone()), ids[..1]);
        assert_eq!(kept(memory), []);
        // Another window may have deleted it first.
        assert_eq!(forget(memory, ids.clone()), ids[..1]);
    }
}
