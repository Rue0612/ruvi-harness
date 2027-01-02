//! The memory of each project, as the daemon holds it (`docs/memory-design.md`
//! §3): opened when the first agent of the project starts, and kept open, so
//! the daemon is its only writer.
//!
//! No agent waits for its memory: one that can't be opened or written is said
//! in the log, and the agent works without it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use collective::memory::store::{Memory, MemoryError};

use crate::agent_stats::now_ms;
use crate::config_memory::MemoryConfig;
use crate::explain::REPOS_DIR;
use crate::log::say;
use crate::registry::RepoIdentity;

/// Directory of the memory inside a repository's data.
const MEMORY_DIR: &str = "memory";

/// The open memory of one project, shared by its agents.
#[derive(Debug)]
pub struct ProjectMemory(Mutex<Memory>);

impl ProjectMemory {
    /// Wraps an already-open [`Memory`] in a [`ProjectMemory`].
    #[must_use]
    pub const fn holding(memory: Memory) -> Self {
        Self(Mutex::new(memory))
    }

    /// Does `work` on the memory, one caller at a time. A failure is only
    /// said in the log.
    pub fn with<T>(&self, work: impl FnOnce(&mut Memory) -> Result<T, MemoryError>) -> Option<T> {
        let mut memory = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        work(&mut memory)
            .inspect_err(|err| say(&format!("the memory is not written: {err}")))
            .ok()
    }
}

/// The memories that are open, by `repo_id`.
#[derive(Clone, Debug)]
pub struct ProjectMemories {
    data_dir: PathBuf,
    open: Arc<Mutex<BTreeMap<String, Arc<ProjectMemory>>>>,
}

impl ProjectMemories {
    /// Those under `data_dir`. Nothing is opened yet.
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            open: Arc::default(),
        }
    }

    /// The memory of the project at `repo_root`, or `None` when the user
    /// turned it off there or it can't be opened. A failure is tried again
    /// for the next agent.
    #[must_use]
    pub fn of(&self, repo_root: &Path, config: &MemoryConfig) -> Option<Arc<ProjectMemory>> {
        if !config.is_on_in(repo_root) {
            return None;
        }
        self.open(repo_root)
            .inspect_err(|why| say(&format!("agents start without memory: {why}")))
            .ok()
    }

    fn open(&self, repo_root: &Path) -> Result<Arc<ProjectMemory>, String> {
        let repo = RepoIdentity::resolve(repo_root).map_err(|err| err.to_string())?;
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(memory) = open.get(&repo.repo_id) {
            return Ok(Arc::clone(memory));
        }
        let dir = self
            .data_dir
            .join(REPOS_DIR)
            .join(&repo.repo_id)
            .join(MEMORY_DIR);
        let mut memory = Memory::open(&dir).map_err(|err| err.to_string())?;
        for problem in memory.problems() {
            say(&format!("left out of the memory: {problem:?}"));
        }
        if let Err(err) = memory.forget_faded(now_ms()) {
            say(&format!("old notes stay in the memory: {err}"));
        }
        if let Err(err) = memory.purge_unanswered(now_ms()) {
            say(&format!("quarantined notes stay in the memory: {err}"));
        }
        let memory = Arc::new(ProjectMemory(Mutex::new(memory)));
        open.insert(repo.repo_id, Arc::clone(&memory));
        Ok(memory)
    }
}

#[cfg(test)]
#[path = "project_memory_tests.rs"]
mod tests;
