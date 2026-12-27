//! Making an agent's worktree again under its old id, to go on with its chat
//! (harness decision `0024`).

use std::path::PathBuf;

use super::{
    AgentWorktree, BRANCH_PREFIX, MAX_AGENT_NAME_LEN, WorktreeError, WorktreeStore,
    create_private_dir, include, validate_agent_name,
};

/// Whether `id` can be an agent's: `<agent>-<n>`. Such an id is safe in a
/// path and a branch name.
#[must_use]
pub fn is_agent_id(id: &str) -> bool {
    id.rsplit_once('-').is_some_and(|(agent, number)| {
        agent.len() <= MAX_AGENT_NAME_LEN
            && validate_agent_name(agent).is_ok()
            && number.parse::<u64>().is_ok_and(|n| n.to_string() == number)
    })
}

impl WorktreeStore {
    /// Where the worktree `id` is. When it is gone, makes an empty directory
    /// there, which [`Self::get_or_remake`] fills.
    pub fn place_of(&self, id: &str) -> Result<PathBuf, WorktreeError> {
        if !is_agent_id(id) {
            return Err(WorktreeError::NotFound(id.to_owned()));
        }
        match self.get(id) {
            Ok(found) if !found.missing => Ok(found.path),
            Ok(_) | Err(WorktreeError::NotFound(_)) => {
                let path = self.base.join(id);
                create_private_dir(&self.base)?;
                create_private_dir(&path)?;
                Ok(path)
            }
            Err(err) => Err(err),
        }
    }

    /// The worktree `id`, and whether it had to be made again. A branch that
    /// is still there has the agent's work, so the new worktree is on it;
    /// without one it starts at the commit `start` answers.
    pub fn get_or_remake(
        &self,
        id: &str,
        start: impl FnOnce() -> Result<String, WorktreeError>,
    ) -> Result<(AgentWorktree, bool), WorktreeError> {
        if !is_agent_id(id) {
            return Err(WorktreeError::NotFound(id.to_owned()));
        }
        let path = self.base.join(id);
        let branch = format!("{BRANCH_PREFIX}{id}");
        let path_text = path.to_string_lossy();
        let commit;
        let rest: &[&str] = match self.get(id) {
            Ok(found) if !found.missing => return Ok((found, false)),
            Ok(_) => &["--", &path_text, &branch],
            Err(WorktreeError::NotFound(_)) => {
                commit = start()?;
                &["-b", &branch, "--", &path_text, &commit]
            }
            Err(err) => return Err(err),
        };
        create_private_dir(&self.base)?;
        self.add_worktree(rest)?;
        include::copy_worktree_includes(&self.repo_root, &path, &self.repo())?;
        let made = AgentWorktree {
            id: id.to_owned(),
            path,
            branch,
            missing: false,
            locked_reason: None,
        };
        Ok((made, true))
    }
}

#[cfg(test)]
#[path = "remake_tests.rs"]
mod tests;
