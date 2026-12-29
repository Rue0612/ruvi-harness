//! The images of an agent's turn: what goes in and what comes out.

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::agent_images;
use crate::agents::AgentSlot;
use crate::backend::BackendKind;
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
        let message = match slot.kind {
            BackendKind::Acp => "this ACP agent does not take images",
            BackendKind::Driver => "this agent's driver takes no images: update it",
        };
        (AGENT_ERROR, message.to_owned())
    })?;
    agent_images::copy_in(dir, sources).map_err(err_code(AGENT_ERROR))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::json;

    use super::*;
    use crate::agents::AgentTable;
    use crate::test_agent::fixture;

    #[test]
    fn acp_slots_report_acp_specific_error_and_supports_images_flag() {
        let fx = fixture();
        let slot = fx.attach_running_agent();

        // Driver slot without images_dir reports driver-update copy and supportsImages: false.
        let err = copies_of(&slot, &[PathBuf::from("/tmp/a.png")]).unwrap_err();
        assert_eq!(err.0, AGENT_ERROR);
        assert!(err.1.contains("update it"), "{}", err.1);
        let list = fx.call("agent/list", &json!({})).unwrap();
        assert_eq!(list["agents"][0]["supportsImages"], json!(false));

        // ACP slot without images_dir reports ACP-specific copy without telling user to update.
        let id = slot.info.id.clone();
        drop(slot);
        let mut acp_slot = std::sync::Arc::try_unwrap(fx.sup.agents.remove(&fx.repo, &id).unwrap())
            .ok()
            .expect("unique slot");
        acp_slot.kind = BackendKind::Acp;
        let acp_err = copies_of(&acp_slot, &[PathBuf::from("/tmp/a.png")]).unwrap_err();
        assert_eq!(acp_err.0, AGENT_ERROR);
        assert!(acp_err.1.contains("ACP"), "{}", acp_err.1);
        assert!(!acp_err.1.contains("update"), "{}", acp_err.1);

        // A slot with images_dir reports supportsImages: true in AgentTable::list.
        acp_slot.images_dir = Some(fx.tmp.path().join("images"));
        let table = AgentTable::default();
        table.insert(acp_slot);
        let listed = serde_json::to_value(table.list()).unwrap();
        assert_eq!(listed[0]["supportsImages"], json!(true));
    }
}
