//! The agents of a repository, as Git has them.

use std::collections::{HashMap, HashSet};
use std::fs;

use super::own::START_REFS;
use super::porcelain::{agent_worktrees, parse_porcelain};
use super::records::{MAKING, canonical};
use super::{AgentWorktree, BRANCH_PREFIX, DOT_GIT, WorktreeError, WorktreeStore};
use crate::git::Git;

/// Prefix of full ref names for agent branches.
const AGENT_BRANCH_REFS: &str = "refs/heads/ruvi/agent/";

/// Shared repository metadata collected once for batch review-waiting checks.
pub(crate) struct WorktreeSnapshot {
    /// Agent worktrees indexed by agent id (same entries as [`WorktreeStore::list`]).
    pub(crate) worktrees: HashMap<String, AgentWorktree>,
    /// Main worktree `HEAD` commit, if resolvable.
    pub(super) head: Option<String>,
    /// Commit ids of `refs/heads/ruvi/agent/<id>`, indexed by `<id>`.
    pub(super) tips: HashMap<String, String>,
    /// Commit ids of `refs/ruvi/start/<id>`, indexed by `<id>`.
    pub(super) starts: HashMap<String, String>,
}

/// Refs resolved in a single `git for-each-ref` pass.
struct AgentRefs {
    branch_ids: Vec<String>,
    tips: HashMap<String, String>,
    starts: HashMap<String, String>,
}

impl WorktreeStore {
    /// Collects the repository's agent worktrees, main `HEAD`, branch tips, and
    /// start commits in a constant three git queries (`worktree list`,
    /// `for-each-ref`, and `rev-parse HEAD`).
    pub(crate) fn waiting_snapshot(&self) -> Result<WorktreeSnapshot, WorktreeError> {
        let (list, elsewhere) = self.worktrees()?;
        let refs = self.agent_and_start_refs()?;
        let elsewhere_ids: HashSet<String> = elsewhere.into_iter().map(|w| w.id).collect();
        let mut worktrees: HashMap<String, AgentWorktree> =
            list.into_iter().map(|w| (w.id.clone(), w)).collect();
        for id in refs.branch_ids {
            if !worktrees.contains_key(&id) && !elsewhere_ids.contains(&id) {
                let worktree = AgentWorktree {
                    path: self.base.join(&id),
                    branch: format!("{BRANCH_PREFIX}{id}"),
                    id: id.clone(),
                    missing: true,
                    locked_reason: None,
                };
                worktrees.insert(id, worktree);
            }
        }
        let head = self.head().ok();
        Ok(WorktreeSnapshot {
            worktrees,
            head,
            tips: refs.tips,
            starts: refs.starts,
        })
    }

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

    /// Number of agent worktrees and leftover agent branches whose id satisfies
    /// `keep`. Matches `self.list()?.into_iter().filter(|w| keep(&w.id)).count()`
    /// without building [`AgentWorktree`] payloads for missing branches.
    pub fn count_matching(&self, keep: impl Fn(&str) -> bool) -> Result<usize, WorktreeError> {
        let (list, elsewhere) = self.worktrees()?;
        let mut seen: HashSet<String> = list
            .iter()
            .chain(&elsewhere)
            .map(|w| w.id.clone())
            .collect();
        let mut count = list.iter().filter(|w| keep(&w.id)).count();
        for id in self.agent_branches()? {
            if seen.insert(id.clone()) && keep(&id) {
                count += 1;
            }
        }
        Ok(count)
    }

    /// The agent worktree `id`.
    pub fn get(&self, id: &str) -> Result<AgentWorktree, WorktreeError> {
        if let Some(found) = self.list()?.into_iter().find(|w| w.id == id) {
            return Ok(found);
        }
        let elsewhere = self.worktrees()?.1.into_iter().find(|w| w.id == id);
        // Or it is of an agent from before the harness had its own repository.
        let before = self.base.join(id);
        let path = elsewhere.map(|w| w.path).or_else(|| {
            fs::symlink_metadata(before.join(DOT_GIT))
                .is_ok()
                .then_some(before)
        });
        let id = id.to_owned();
        Err(match path {
            Some(path) => WorktreeError::Elsewhere { id, path },
            None if agent_branches_in(&self.project())?.contains(&id) => WorktreeError::Before(id),
            None => WorktreeError::NotFound(id),
        })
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
        agent_branches_in(&self.repo())
    }

    /// Resolves every `refs/heads/ruvi/agent/<id>` branch tip and
    /// `refs/ruvi/start/<id>` fork commit in one `git for-each-ref` call.
    fn agent_and_start_refs(&self) -> Result<AgentRefs, WorktreeError> {
        let refs = self.repo().run(&[
            "for-each-ref",
            "--format=%(refname) %(objecttype) %(objectname) %(*objecttype) %(*objectname)",
            AGENT_BRANCH_REFS,
            START_REFS,
        ])?;
        let mut branch_ids = Vec::new();
        let mut tips = HashMap::new();
        let mut starts = HashMap::new();
        for line in refs.lines() {
            let mut fields = line.split_ascii_whitespace();
            let Some(refname) = fields.next() else {
                continue;
            };
            let object_type = fields.next();
            let object_name = fields.next();
            let deref_type = fields.next();
            let deref_name = fields.next();
            let commit = match (object_type, object_name, deref_type, deref_name) {
                (Some("commit"), Some(oid), _, _) | (_, _, Some("commit"), Some(oid)) => Some(oid),
                _ => None,
            };
            if let Some(id) = refname.strip_prefix(AGENT_BRANCH_REFS) {
                branch_ids.push(id.to_owned());
                if let Some(oid) = commit {
                    tips.insert(id.to_owned(), oid.to_owned());
                }
            } else if let Some(id) = refname.strip_prefix(START_REFS)
                && let Some(oid) = commit
            {
                starts.insert(id.to_owned(), oid.to_owned());
            }
        }
        Ok(AgentRefs {
            branch_ids,
            tips,
            starts,
        })
    }
}

/// Ids of the agents with a branch in the repository of `git`.
pub(super) fn agent_branches_in(git: &Git) -> Result<Vec<String>, WorktreeError> {
    let refs = git.run(&[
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

fn is_half_made(worktree: &AgentWorktree) -> bool {
    worktree.locked_reason.as_deref() == Some(MAKING)
}
