//! Where `find_uses` takes its links: the agent's worktree as it is now, the
//! same files as `repo_map` ([`WorktreeMap`]).
//!
//! The commit is indexed through the shared per-blob cache, and the files
//! `git status` shows changed are read again. The links are resolved again
//! for each call: a change in one file can change what a name in another
//! one means.

use std::collections::BTreeMap;
use std::path::PathBuf;

use collective::cartography::names::CrateNames;

use crate::agent_find_uses::{ProjectUses, UsesSource};
use crate::agent_surgical_map::MapQuery;
use crate::cartography::{
    DEFAULT_BLOB_TIMEOUT, FileIndex, SkipCause, TreeIndex, file_index, graph_of, index_tree_with,
};
use crate::git_reader::ObjectId;
use crate::supervisor::Supervisor;
use crate::supervisor_surgical_map::{
    ChangedFile, MapBackend, WorktreeMap, changed_files, current_status,
};

impl Supervisor {
    /// The symbols of the Rust files `commit` has, and what each one names.
    ///
    /// # Errors
    /// When git or the parser helper can't read them.
    pub(crate) fn links_at(
        &self,
        objects: &[PathBuf],
        commit: ObjectId,
    ) -> Result<TreeIndex, String> {
        let mut reader = self.shared_object_reader(objects);
        let tree = reader
            .request(|reader| reader.tree_of(commit))
            .map_err(|err| err.to_string())?;
        let sandbox = self.indexer_sandbox()?;
        index_tree_with(
            &mut reader,
            &self.cartography.blobs,
            &|| sandbox.command(),
            DEFAULT_BLOB_TIMEOUT,
            tree,
        )
        .map_err(|err| err.to_string())
    }
}

impl UsesSource for WorktreeMap {
    fn uses(&self) -> Result<ProjectUses, String> {
        worktree_uses(self)
    }
}

/// The links of the committed files, with the changed ones as they are now.
/// The names of the crates come from the committed manifests.
pub(crate) fn worktree_uses<B: MapBackend>(backend: &B) -> Result<ProjectUses, String> {
    let status = current_status(backend)?;
    let (mut files, crates) = match &status.head {
        Some(head) => {
            let index = backend.committed_links(head)?;
            (index.files, index.crates)
        }
        None => (BTreeMap::new(), CrateNames::new()),
    };
    for (path, change) in changed_files(backend, &status, MapQuery::default())? {
        let index = match change {
            ChangedFile::Deleted => {
                files.remove(&path);
                continue;
            }
            ChangedFile::Indexed(answer) => file_index(path.clone(), &answer),
            ChangedFile::Unreadable => FileIndex::Skipped(SkipCause::Crashed),
        };
        files.insert(path, index);
    }
    let unindexed = files
        .values()
        .filter(|file| matches!(file, FileIndex::Skipped(_)))
        .count();
    Ok(ProjectUses {
        graph: graph_of(&files, &crates),
        unindexed,
    })
}

#[cfg(test)]
#[path = "supervisor_find_uses_tests.rs"]
mod tests;
