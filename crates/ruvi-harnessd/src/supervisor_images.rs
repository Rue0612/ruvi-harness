//! The images of an agent's turn: what goes in and what comes out.

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::agent_images;
use crate::agents::AgentSlot;
use crate::supervisor::{AGENT_ERROR, RpcError, Supervisor, err_code};
use crate::worktrees::WorktreeStore;

impl Supervisor {
    /// The image files the worktree of `slot` has changed. None when git
    /// cannot say: a missing card costs less than a failed turn.
    pub(crate) fn images_of(&self, slot: &AgentSlot) -> BTreeSet<agent_images::Seen> {
        let info = &slot.info;
        let changed = WorktreeStore::open(&info.repo_root, self.collective.data_dir())
            .and_then(|store| store.changed_paths(&info.id))
            .unwrap_or_default();
        agent_images::images_among(&info.worktree, &changed)
    }
}

/// Copies `sources` where the agent of `slot` can read them.
pub(crate) fn copies_of(slot: &AgentSlot, sources: &[PathBuf]) -> Result<Vec<PathBuf>, RpcError> {
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let dir = slot.images_dir.as_deref().ok_or_else(|| {
        let message = "this agent's driver takes no images: update it";
        (AGENT_ERROR, message.to_owned())
    })?;
    agent_images::copy_in(dir, sources).map_err(err_code(AGENT_ERROR))
}
