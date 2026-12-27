//! Removes the proof copies of agents whose worktree is gone
//! (`docs/test-proofs-design.md` §4).
//!
//! `review/proofs` keeps two scratch worktrees per agent, `red` and `head`,
//! and their build directories, under `<data>/agents/<project key>/<id>/
//! proofs`. They hold nothing of the user's: every run checks them out
//! again with `--force` and `git clean -ffdx`. **Safest:** once the agent's
//! worktree is removed, its copies of the project go too, so no copy of
//! the code stays on disk after the agent.
//!
//! Only paths the daemon builds itself are removed, never one read from a
//! file. A symbolic link is removed as a link, so nothing outside the
//! agent's directory is followed or touched.

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::Path;

use crate::supervisor::Supervisor;
use crate::supervisor_mutants::MUTANT_DIR;
use crate::supervisor_proofs::{HEAD_DIR, PROOFS_DIR, RED_DIR, RunSlot};
use crate::worktrees::closed::delete;
use crate::worktrees::{WorktreeError, WorktreeStore, validate_agent_name};

impl Supervisor {
    /// Removes the proof copies of every agent of `store`'s project that has
    /// no worktree any more, even if its branch is left. Also those left
    /// before this cleanup existed or by a removal that stopped halfway. Agents whose proofs are running
    /// are skipped: their run removes the copies when it ends. Answers one
    /// line per agent whose copies could not be removed; a later sweep tries
    /// again.
    pub(crate) fn sweep_proofs(&self, store: &WorktreeStore) -> Vec<String> {
        let live: BTreeSet<String> = match store.list() {
            Ok(worktrees) => {
                let there = worktrees.into_iter().filter(|w| !w.missing);
                there.map(|w| w.id).collect()
            }
            Err(err) => return vec![err.to_string()],
        };
        let Ok(entries) = std::fs::read_dir(self.agents_dir(store)) else {
            return Vec::new();
        };
        let mut kept = Vec::new();
        for entry in entries.flatten() {
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            // Only agent names are directories the daemon made.
            if live.contains(&id) || validate_agent_name(&id).is_err() {
                continue;
            }
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let dir = entry.path().join(PROOFS_DIR);
            let (Some(_proofs), Some(_mutants)) =
                (RunSlot::take(&dir), RunSlot::take(&dir.join(MUTANT_DIR)))
            else {
                continue;
            };
            if let Err(err) = remove_proofs(store, &dir) {
                kept.push(format!("{id}: {err}"));
            }
        }
        kept
    }
}

/// Removes the `red` and `head` scratch worktrees under `dir`, git's
/// records of them, and then `dir` with its build directories. Nothing
/// there is the user's. Doing it again after a failure finishes the job.
///
/// # Errors
/// When git or the file system fails.
pub(crate) fn remove_proofs(store: &WorktreeStore, dir: &Path) -> Result<(), WorktreeError> {
    let there = is_real_dir(dir)?;
    for side in [RED_DIR, HEAD_DIR, MUTANT_DIR] {
        let side = dir.join(side);
        // A link goes here, so it is not followed there.
        if there {
            is_real_dir(&side)?;
        }
        // Also the record of one that is gone, left by a removal that stopped.
        store.remove_scratch(&side)?;
    }
    if there {
        // Does not follow symbolic links: a link inside is removed as a link.
        delete(dir)?;
    }
    Ok(())
}

/// Whether `path` is a directory itself, not a link to one. A link or a
/// file there is removed, never followed; a missing path is `false`.
fn is_real_dir(path: &Path) -> Result<bool, WorktreeError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => {
            std::fs::remove_file(path)?;
            Ok(false)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
#[path = "supervisor_proofs_cleanup_tests.rs"]
mod tests;
