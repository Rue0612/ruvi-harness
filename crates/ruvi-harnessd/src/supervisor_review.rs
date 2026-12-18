//! `review/prepare`: what an agent's work since a commit holds for Ruvi's
//! `review/propose` (`docs/walkthrough-design.md` §2).

use std::path::PathBuf;

use serde::Deserialize;
use serde_json::json;

use crate::git_reader::{GitReader, GitReaderSpec, ObjectId};
use crate::review::build_plan;
use crate::supervisor::{
    INVALID_PARAMS, REVIEW_ERROR, RpcResult, Supervisor, WORKTREE_ERROR, err_code, parse_params,
};
use crate::worktrees::WorktreeStore;

/// Directory under the data dir that holds the git reader's shims.
const GIT_SHIMS_DIR: &str = "git-shims";
/// Objects directory inside a repository's common git directory.
const OBJECTS_DIR: &str = "objects";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewPrepareParams {
    repo_path: PathBuf,
    id: String,
    /// The commit the previous review of this agent ended at; without it the
    /// review starts where the agent's branch forked from `HEAD`.
    #[serde(default)]
    since: Option<String>,
}

impl Supervisor {
    /// Commits what the agent left uncommitted, then answers
    /// `{ base, head, plan }` for the agent's work from `since` (or the fork
    /// point) to its branch tip.
    pub(crate) fn handle_review_prepare(&self, params: serde_json::Value) -> RpcResult {
        let req: ReviewPrepareParams = parse_params(params)?;
        let since = req
            .since
            .as_deref()
            .map(ObjectId::parse)
            .transpose()
            .map_err(|e| (INVALID_PARAMS, format!("since: {e}")))?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        store
            .checkpoint(
                &req.id,
                &self.config.checkpoint_message,
                &self.config.identity(),
            )
            .map_err(err_code(WORKTREE_ERROR))?;
        let range = store
            .review_range(&req.id)
            .map_err(err_code(WORKTREE_ERROR))?;
        let head = ObjectId::parse(&range.tip).map_err(err_code(REVIEW_ERROR))?;
        let base = match since {
            Some(since) => since,
            None => ObjectId::parse(&range.fork).map_err(err_code(REVIEW_ERROR))?,
        };
        let trampoline = self
            .trampoline
            .clone()
            .ok_or_else(|| (REVIEW_ERROR, "no sandbox trampoline".to_owned()))?;
        let spec = GitReaderSpec::new(
            trampoline,
            self.collective.data_dir().join(GIT_SHIMS_DIR),
            store.common_dir().join(OBJECTS_DIR),
        )
        .map_err(err_code(REVIEW_ERROR))?;
        let mut reader = GitReader::open(spec).map_err(err_code(REVIEW_ERROR))?;
        let base_tree = reader.tree_of(base).map_err(err_code(REVIEW_ERROR))?;
        let head_tree = reader.tree_of(head).map_err(err_code(REVIEW_ERROR))?;
        let diff = reader
            .changed_files(base_tree, head_tree)
            .map_err(err_code(REVIEW_ERROR))?;
        let plan = build_plan(&mut reader, diff).map_err(err_code(REVIEW_ERROR))?;
        Ok(json!({
            "base": base.as_str(),
            "head": head.as_str(),
            "plan": plan.to_json(),
        }))
    }
}
