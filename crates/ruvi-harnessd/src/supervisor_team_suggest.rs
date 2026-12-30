//! Reads what the suggestion of a project's areas comes from (decision
//! `0037`): the code of its last commit and the commits before it, both
//! through the confined git reader and parser helper.

use collective::team::areas::{AreaError, FileCounts, WantedArea, count_files};
use collective::team::suggest::{Evidence, Suggestion, suggest, uses_of};

use crate::cartography::{DEFAULT_BLOB_TIMEOUT, index_tree_with};
use crate::git_reader::{GitReadError, ObjectId, TreeDiff};
use crate::supervisor::Supervisor;
use crate::worktrees::WorktreeStore;

/// The files that each of `commits` changed.
pub(crate) fn changed_together(commits: Vec<TreeDiff>) -> Vec<Vec<String>> {
    let paths = |diff: TreeDiff| diff.changes.into_iter().map(|change| change.path);
    commits
        .into_iter()
        .map(|diff| paths(diff).collect())
        .collect()
}

impl Supervisor {
    /// The areas that the last commit of the project suggests.
    pub(crate) fn suggest_areas(&self, store: &WorktreeStore) -> Result<Suggestion, String> {
        let head = store.head().map_err(|err| err.to_string())?;
        let head = ObjectId::parse(&head).map_err(|err| err.to_string())?;
        let objects = [store.project_objects()];
        let mut reader = self.shared_object_reader(&objects);
        let sandbox = self.indexer_sandbox()?;

        let tree = reader.request(|reader| reader.tree_of(head));
        let tree = tree.map_err(|err| err.to_string())?;
        let index = index_tree_with(
            &mut reader,
            &self.cartography.blobs,
            &|| sandbox.command(),
            DEFAULT_BLOB_TIMEOUT,
            tree,
        );
        let index = index.map_err(|err| err.to_string())?;
        let history = match reader.request(|reader| reader.history(head)) {
            Ok(commits) => commits,
            // A shallow clone lacks its older commits. The code alone still
            // says enough.
            Err(GitReadError::Failed { .. }) => Vec::new(),
            Err(err) => return Err(err.to_string()),
        };
        let history = changed_together(history);
        let graph = index.graph();
        Ok(suggest(&Evidence {
            files: index.files.keys().map(String::as_str).collect(),
            uses: uses_of(&graph),
            history: &history,
        }))
    }
    /// How many files of the last commit each path of `areas` has. The outer
    /// error is about the repository, the inner one about `areas`.
    pub(crate) fn count_area_files(
        &self,
        store: &WorktreeStore,
        areas: &[WantedArea],
    ) -> Result<Result<FileCounts, AreaError>, String> {
        // Wrong areas are told also when there is no commit to read.
        if let Err(wrong) = count_files(areas, []) {
            return Ok(Err(wrong));
        }
        let head = store.head().map_err(|err| err.to_string())?;
        let head = ObjectId::parse(&head).map_err(|err| err.to_string())?;
        let objects = [store.project_objects()];
        let reader = self.shared_object_reader(&objects);
        let files = reader.request(|reader| {
            let tree = reader.tree_of(head)?;
            reader.list_tree(tree)
        });
        let files = files.map_err(|err| err.to_string())?.files;
        Ok(count_files(
            areas,
            files.iter().map(|file| file.path.as_str()),
        ))
    }
}
