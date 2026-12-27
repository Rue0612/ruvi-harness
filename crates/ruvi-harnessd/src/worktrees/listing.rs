//! The agents of a repository, as Git has them.

use super::porcelain::{agent_worktrees, parse_porcelain};
use super::records::{MAKING, canonical};
use super::{AgentWorktree, BRANCH_PREFIX, WorktreeError, WorktreeStore};

impl WorktreeStore {
    /// Every agent of the repository: its worktrees, then agent branches whose
    /// worktree directory is gone (`missing`), so leftover work stays visible
    /// until it is removed. One that is half made counts as gone. Those kept
    /// [`WorktreeError::Elsewhere`] are left out.
    pub fn list(&self) -> Result<Vec<AgentWorktree>, WorktreeError> {
        let (mut list, elsewhere) = self.worktrees()?;
        for id in self.agent_branches()? {
            if !list.iter().chain(&elsewhere).any(|w| w.id == id) {
                list.push(AgentWorktree {
                    path: self.base.join(&id),
                    branch: format!("{BRANCH_PREFIX}{id}"),
                    id,
                    missing: true,
                    locked_reason: None,
                });
            }
        }
        Ok(list)
    }

    /// The agent worktree `id`.
    pub fn get(&self, id: &str) -> Result<AgentWorktree, WorktreeError> {
        if let Some(found) = self.list()?.into_iter().find(|w| w.id == id) {
            return Ok(found);
        }
        let elsewhere = self.worktrees()?.1.into_iter().find(|w| w.id == id);
        Err(elsewhere.map_or_else(
            || WorktreeError::NotFound(id.to_owned()),
            |w| WorktreeError::Elsewhere {
                id: w.id,
                path: w.path,
            },
        ))
    }

    /// The worktrees on an agent's branch: those of this store, and others.
    fn worktrees(&self) -> Result<(Vec<AgentWorktree>, Vec<AgentWorktree>), WorktreeError> {
        let text = self.repo().run(&["worktree", "list", "--porcelain"])?;
        let base = canonical(&self.base);
        let (mut own, elsewhere): (Vec<_>, Vec<_>) = agent_worktrees(parse_porcelain(&text))
            .into_iter()
            .partition(|w| w.path.parent().map(canonical).as_deref() == Some(base.as_path()));
        for half_made in own.iter_mut().filter(|w| is_half_made(w)) {
            half_made.missing = true;
            half_made.locked_reason = None;
        }
        Ok((own, elsewhere))
    }

    /// Ids of every `ruvi/agent/*` branch.
    pub(super) fn agent_branches(&self) -> Result<Vec<String>, WorktreeError> {
        let refs = self.repo().run(&[
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/heads/{BRANCH_PREFIX}"),
        ])?;
        Ok(refs
            .lines()
            // Whole names: git changes the short one when a tag has it too.
            .filter_map(|r| r.strip_prefix("refs/heads/")?.strip_prefix(BRANCH_PREFIX))
            .map(str::to_owned)
            .collect())
    }
}

fn is_half_made(worktree: &AgentWorktree) -> bool {
    worktree.locked_reason.as_deref() == Some(MAKING)
}
