//! What an agent's tools write in the memory of its project.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::agent_shell_git::ShellGit;
use crate::agent_test_note::{AgentWork, WorkSource};
use crate::agent_test_record::TestRecord;
use crate::agent_zone_c::CommandConsole;
use crate::supervisor::Supervisor;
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
    /// Records the test runs of the agent `id` of the project at `root`,
    /// unless the memory is off there.
    pub(crate) fn test_record(
        &self,
        (root, id): (&Path, &str),
        git: &Arc<ShellGit>,
        hasher: &Arc<dyn CommandConsole>,
    ) -> Option<TestRecord> {
        let memory = self.memories.of(root, &self.config.memory)?;
        let work = Box::new(WorkOfAgent {
            supervisor: self.clone(),
            root: root.to_path_buf(),
            id: id.to_owned(),
        });
        Some(TestRecord::new(memory, git, hasher, work))
    }
}

#[cfg(test)]
#[path = "supervisor_memory_tests.rs"]
mod tests;
