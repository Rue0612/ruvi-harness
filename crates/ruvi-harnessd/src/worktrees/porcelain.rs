//! Porcelain parser for `git worktree list --porcelain`.

use std::path::PathBuf;

use super::{AgentWorktree, BRANCH_PREFIX};

/// One entry of `git worktree list --porcelain`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct PorcelainEntry {
    pub(super) path: PathBuf,
    /// Full ref, e.g. `refs/heads/main`; `None` when detached.
    pub(super) branch: Option<String>,
    pub(super) prunable: bool,
    /// `Some("")` when locked without a reason, `Some(reason)` with reason.
    pub(super) locked_reason: Option<String>,
}

/// Parses `git worktree list --porcelain`: blocks separated by blank lines,
/// each starting with `worktree <path>`.
pub(super) fn parse_porcelain(text: &str) -> Vec<PorcelainEntry> {
    let mut entries = Vec::new();
    let mut current: Option<PorcelainEntry> = None;
    for line in text.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            entries.extend(current.take());
            current = Some(PorcelainEntry {
                path: PathBuf::from(path),
                ..PorcelainEntry::default()
            });
        } else if let Some(entry) = current.as_mut() {
            if let Some(branch) = line.strip_prefix("branch ") {
                entry.branch = Some(branch.to_owned());
            } else if line == "prunable" || line.starts_with("prunable ") {
                entry.prunable = true;
            } else if line == "locked" {
                entry.locked_reason = Some(String::new());
            } else if let Some(reason) = line.strip_prefix("locked ") {
                entry.locked_reason = Some(reason.to_owned());
            }
        }
    }
    entries.extend(current);
    entries
}

/// The agent worktrees among `entries`: those on a `ruvi/agent/` branch.
pub(super) fn agent_worktrees(entries: Vec<PorcelainEntry>) -> Vec<AgentWorktree> {
    let prefix = format!("refs/heads/{BRANCH_PREFIX}");
    entries
        .into_iter()
        .filter_map(|e| {
            let id = e.branch.as_deref()?.strip_prefix(&prefix)?.to_owned();
            Some(AgentWorktree {
                branch: format!("{BRANCH_PREFIX}{id}"),
                id,
                path: e.path,
                missing: e.prunable,
                locked_reason: e.locked_reason,
            })
        })
        .collect()
}
