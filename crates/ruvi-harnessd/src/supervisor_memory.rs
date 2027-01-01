//! What an agent's tools write in the memory of its project.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::agent_memory_search::{AgentNotes, NotesTask};
use crate::agent_shell_git::ShellGit;
use crate::agent_surgical::SurgicalReads;
use crate::agent_test_note::{AgentWork, WorkSource};
use crate::agent_test_record::{TestMemory, TestRecord};
use crate::agent_zone_c::CommandConsole;
use crate::agents::AgentSlot;
use crate::supervisor::Supervisor;
use crate::supervisor_project_chat::is_project_chat;
use crate::supervisor_surgical_map::WorktreeMap;
use crate::worktrees::WorktreeStore;

/// The work of one agent, against the code the user accepted.
#[derive(Debug)]
struct WorkOfAgent {
    supervisor: Supervisor,
    root: PathBuf,
    id: String,
}

impl WorkSource for WorkOfAgent {
    fn work(&self) -> Result<AgentWork, String> {
        let supervisor = &self.supervisor;
        let files = supervisor.work_files(&self.root, &self.id);
        let (accepted, _, work) = files.map_err(|(_, err)| err)?;
        let store = WorktreeStore::open(&self.root, supervisor.collective.data_dir())
            .map_err(|err| err.to_string())?;
        Ok(AgentWork {
            accepted: supervisor.symbols_at(&store.objects(), accepted)?,
            changed: work.changed,
        })
    }
}

impl Supervisor {
    /// What the agent `id` has of the memory of the project at `root`, for the
    /// files that `map` and `reads` show, unless the memory is off there.
    pub(crate) fn notes_for(
        &self,
        (root, id): (&Path, &str),
        map: WorktreeMap,
        reads: &Arc<SurgicalReads>,
    ) -> Option<Arc<AgentNotes>> {
        let memory = self.memories.of(root, &self.config.memory)?;
        let texts = Box::new(Arc::clone(reads));
        let notes = AgentNotes::new(memory, Box::new(map), texts, id.to_owned());
        Some(Arc::new(if is_project_chat(id) {
            notes.of_project_chat()
        } else {
            notes
        }))
    }

    /// `message` as the agent of `slot` gets it, after the notes that fit it
    /// when its conversation starts.
    pub(crate) fn with_notes(&self, slot: &AgentSlot, message: String) -> String {
        let Some(notes) = &slot.notes else {
            return message;
        };
        let capsule = self.chats.capsule(&slot.chat);
        notes.before(
            capsule.map(|capsule| NotesTask {
                id: capsule.task_id,
                secrets: Arc::clone(&slot.secrets),
            }),
            message,
        )
    }

    /// Watches the test runs of the agent `id` of the project at `root`, and
    /// records them in its memory unless that is off.
    pub(crate) fn test_record(
        &self,
        (root, id): (&Path, &str),
        git: &Arc<ShellGit>,
        hasher: &Arc<dyn CommandConsole>,
    ) -> TestRecord {
        let memory = self.memories.of(root, &self.config.memory);
        let memory = memory.map(|memory| TestMemory {
            memory,
            work: Box::new(WorkOfAgent {
                supervisor: self.clone(),
                root: root.to_path_buf(),
                id: id.to_owned(),
            }),
        });
        TestRecord::new(git, hasher, memory)
    }
}

#[cfg(test)]
#[path = "supervisor_memory_tests.rs"]
mod tests;
