//! `review/prepare`: what an agent's work since a commit holds for Ruvi's
//! `review/propose` (`docs/walkthrough-design.md` §2).

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::json;

use ruvi_harness_sandbox::Bubblewrap;

use crate::cartography::{
    DEFAULT_BLOB_TIMEOUT, Indexer, IndexerSandbox, TreeIndex, find_indexer, index_tree,
};
use crate::git_reader::{GitReader, GitReaderSpec, ObjectId, TreeDiff};
use crate::review::{ReviewPlan, build_plan};
use crate::supervisor::{
    INVALID_PARAMS, REVIEW_ERROR, RpcError, RpcResult, Supervisor, WORKTREE_ERROR, err_code,
    parse_params,
};
use crate::walkthrough::{ChangedFile, SYMBOLS_FIELD, Status, WalkthroughInput, build_flow};
use crate::worktrees::WorktreeStore;
use collective::cartography::graph::SymbolGraph;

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
        let mut reader = self.object_reader(&store)?;
        let base_tree = reader.tree_of(base).map_err(err_code(REVIEW_ERROR))?;
        let head_tree = reader.tree_of(head).map_err(err_code(REVIEW_ERROR))?;
        let diff = reader
            .changed_files(base_tree, head_tree)
            .map_err(err_code(REVIEW_ERROR))?;
        let mut files = changed_files(&diff);
        let mut plan = build_plan(&mut reader, diff).map_err(err_code(REVIEW_ERROR))?;
        for file in &mut files {
            file.hidden = plan.hidden.remove(&file.path).unwrap_or_default();
            file.script = plan.scripts.contains(&file.path);
        }
        let mut answer = json!({
            "base": base.as_str(),
            "head": head.as_str(),
            "plan": plan.to_json(),
            "walkthrough": null,
        });
        if !plan.is_empty() {
            match self.walkthrough(&mut reader, (base_tree, head_tree), files, &plan) {
                Ok(flow) => answer["walkthrough"] = flow,
                // The review stands without its walkthrough.
                Err(why) => answer["walkthroughError"] = json!(why),
            }
        }
        if let Some(symbols) = answer["walkthrough"]
            .as_object_mut()
            .and_then(|flow| flow.remove(SYMBOLS_FIELD))
        {
            answer["walkthroughSymbols"] = symbols;
        }
        Ok(answer)
    }

    /// The confined reader of the repository's objects.
    pub(crate) fn object_reader(&self, store: &WorktreeStore) -> Result<GitReader, RpcError> {
        let spec = self.reader_spec(&store.common_dir().join(OBJECTS_DIR))?;
        GitReader::open(spec).map_err(err_code(REVIEW_ERROR))
    }

    /// Runs `f` with the shared confined [`GitReader`] for `objects_dir`,
    /// reusing an open reader across calls and dropping it to reopen on
    /// process failure or timeout.
    pub(crate) fn with_object_reader<T, E>(
        &self,
        objects_dir: &Path,
        should_drop: impl Fn(&E) -> bool,
        map_open_err: impl Fn(String) -> E,
        f: impl FnOnce(&mut GitReader) -> Result<T, E>,
    ) -> Result<T, E> {
        self.cartography.readers.with_reader(
            objects_dir,
            || {
                let spec = self
                    .reader_spec(objects_dir)
                    .map_err(|(_, line)| map_open_err(line))?;
                GitReader::open(spec).map_err(|err| map_open_err(err.to_string()))
            },
            should_drop,
            f,
        )
    }

    fn reader_spec(&self, objects_dir: &Path) -> Result<GitReaderSpec, RpcError> {
        let trampoline = self
            .trampoline
            .clone()
            .ok_or_else(|| (REVIEW_ERROR, "no sandbox trampoline".to_owned()))?;
        GitReaderSpec::new(
            trampoline,
            self.collective.data_dir().join(GIT_SHIMS_DIR),
            objects_dir.to_path_buf(),
        )
        .map_err(err_code(REVIEW_ERROR))
    }

    /// Where the indexer helper runs, or why it cannot.
    pub(crate) fn indexer_sandbox(&self) -> Result<IndexerSandbox, String> {
        let trampoline = self.trampoline.clone().ok_or("no sandbox trampoline")?;
        let helper = find_indexer(&trampoline)
            .ok_or("the indexer helper is not installed next to the daemon")?;
        let bubblewrap =
            Bubblewrap::find(std::env::var_os("PATH").as_deref()).ok_or("bwrap is not in PATH")?;
        Ok(IndexerSandbox {
            bubblewrap,
            trampoline,
            helper,
        })
    }

    /// The symbol graphs of `trees`, parsing only blobs the shared cache
    /// lacks.
    pub(crate) fn graphs(
        &self,
        reader: &mut GitReader,
        trees: [ObjectId; 2],
    ) -> Result<[SymbolGraph; 2], String> {
        Ok(self.indexes(reader, trees)?.map(|index| index.graph()))
    }

    /// The indexes of `trees`, as in [`graphs`](Self::graphs).
    fn indexes(
        &self,
        reader: &mut GitReader,
        trees: [ObjectId; 2],
    ) -> Result<[TreeIndex; 2], String> {
        let sandbox = self.indexer_sandbox()?;
        let launch = || sandbox.command();
        let mut indexer = Indexer {
            reader,
            cache: &self.cartography.blobs,
            launch: &launch,
            timeout: DEFAULT_BLOB_TIMEOUT,
        };
        let [base, head] = trees;
        let base = index_tree(&mut indexer, base).map_err(|e| e.to_string())?;
        let head = index_tree(&mut indexer, head).map_err(|e| e.to_string())?;
        Ok([base, head])
    }

    /// The walkthrough of the change between two trees (harness
    /// `docs/walkthrough-design.md` §3), indexed by the confined helper.
    fn walkthrough(
        &self,
        reader: &mut GitReader,
        (base, head): (ObjectId, ObjectId),
        mut files: Vec<ChangedFile>,
        plan: &ReviewPlan,
    ) -> Result<serde_json::Value, String> {
        let [base, head] = self.indexes(reader, [base, head])?;
        for file in &mut files {
            file.build_code = head.build_code.contains(&file.path);
        }
        let left_for_merge: Vec<(String, String)> = plan
            .left_out
            .iter()
            .map(|l| (l.path.clone(), l.reason.describe().to_owned()))
            .collect();
        Ok(build_flow(&WalkthroughInput {
            base: &base.graph(),
            head: &head.graph(),
            files: &files,
            held: &left_for_merge,
        }))
    }
}

/// The changed paths of `diff` and how each changed.
fn changed_files(diff: &TreeDiff) -> Vec<ChangedFile> {
    diff.changes
        .iter()
        .filter_map(|change| {
            let status = match (change.old, change.new) {
                (None, Some(_)) => Status::Added,
                (Some(_), None) => Status::Removed,
                (Some(_), Some(_)) => Status::Changed,
                (None, None) => return None,
            };
            Some(ChangedFile {
                path: change.path.clone(),
                status,
                hidden: Vec::new(),
                build_code: false,
                script: false,
            })
        })
        .collect()
}
