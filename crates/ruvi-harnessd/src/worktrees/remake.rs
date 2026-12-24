//! Making an agent's worktree again under its old id, to go on with its chat
//! (harness decision `0024`).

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
    /// The worktree `id`, and whether it had to be made again. A branch that
    /// is still there has the agent's work, so the new worktree is on it;
    /// without one it starts at the current `HEAD` of the main worktree.
    pub fn get_or_remake(&self, id: &str) -> Result<(AgentWorktree, bool), WorktreeError> {
        if !is_agent_id(id) {
            return Err(WorktreeError::NotFound(id.to_owned()));
        }
        let path = self.base.join(id);
        let branch = format!("{BRANCH_PREFIX}{id}");
        let path_text = path.to_string_lossy();
        let add = ["worktree", "add", "--quiet"];
        let rest: &[&str] = match self.get(id) {
            Ok(found) if !found.missing => return Ok((found, false)),
            Ok(_) => &["--", &path_text, &branch],
            Err(WorktreeError::NotFound(_)) => &["-b", &branch, "--", &path_text, "HEAD"],
            Err(err) => return Err(err),
        };
        create_private_dir(&self.base)?;
        self.repo().run(&[&add, rest].concat())?;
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
