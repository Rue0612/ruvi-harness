//! `review/prepare`: what an agent's work since a commit holds for Ruvi's
//! `review/propose` (`docs/walkthrough-design.md` §2).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::json;

use ruvi_harness_sandbox::{SandboxError, Sandboxes};

use crate::cartography::{
    CommittedLinks, DEFAULT_BLOB_TIMEOUT, IndexerSandbox, SharedTreeLinksCache, TreeReader,
    find_indexer, index_tree_with,
};
use crate::chats::{Chat, ChatKey, WorksFor};
use crate::git_reader::{
    GitReadError, GitReader, GitReaderSpec, ObjectId, ObjectReader, SharedReader, TreeChange,
    TreeDiff,
};
use crate::review::{ReviewPlan, build_plan};
use crate::supervisor::{
    INVALID_PARAMS, REVIEW_ERROR, RpcError, RpcResult, Supervisor, WORKTREE_ERROR, err_code,
    parse_params,
};
use crate::supervisor_team_review::ReviewEnds;
use crate::walkthrough::{ChangedFile, SYMBOLS_FIELD, Status, WalkthroughInput, build_flow};
use crate::worktrees::photo::Photo;
use crate::worktrees::{ReviewRange, WorktreeStore};
use collective::cartography::graph::SymbolGraph;

/// Directory under the data dir that holds the git reader's shims.
const GIT_SHIMS_DIR: &str = "git-shims";
/// In the answer's plan, the path of the test that judged the work.
const JUDGING_TEST_FIELD: &str = "judgingTest";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewPrepareParams {
    repo_path: PathBuf,
    id: String,
    /// The commit the previous review of this agent ended at; without it,
    /// [`Supervisor::review_base`] says.
    #[serde(default)]
    since: Option<String>,
}

impl Supervisor {
    /// Commits what the agent left uncommitted, then answers
    /// `{ base, head, plan, walkthrough, explain }` for the agent's work from `since` (or the fork
    /// point) to its branch tip. `base` has the accepted code the agent got
    /// on the way, so the review holds only its own work. When the work is a
    /// task's that waits for the user, `head` also has the test that judged
    /// it, and the plan names it.
    ///
    /// Also `title` and `ofTeam` of the agent's chat, if it has one, and
    /// `pullRequest`, the accepted code that is not in the user's files.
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
        // Of a worktree that is gone, the branch has all there is.
        if !store
            .get(&req.id)
            .map_err(err_code(WORKTREE_ERROR))?
            .missing
        {
            store
                .checkpoint(
                    &req.id,
                    &self.config.checkpoint_message,
                    &self.config.identity(),
                )
                .map_err(err_code(WORKTREE_ERROR))?;
        }
        let range = store
            .review_range(&req.id)
            .map_err(err_code(WORKTREE_ERROR))?;
        let ReviewEnds {
            base,
            head,
            judged_by,
        } = self.review_ends(&store, &req.id, &range, since)?;
        let mut reader = self.shared_store_reader(&store);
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
            "explain": self.config.explain_reviews,
            "pullRequest": self.sent_not_here(&store, &req.id),
        });
        if let Some(chat) = self.chat_of(&store, &req.id) {
            answer["title"] = json!(chat.title);
            answer["ofTeam"] = json!(chat.works_for == WorksFor::Team);
        }
        if let Some(test) = judged_by {
            answer["plan"][JUDGING_TEST_FIELD] = json!(test.file.path());
        }
        if !plan.is_empty() {
            let objects = store.objects();
            match self.walkthrough(
                &objects[0],
                &mut reader,
                (base_tree, head_tree),
                files,
                &plan,
            ) {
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

    fn chat_of(&self, store: &WorktreeStore, id: &str) -> Option<Chat> {
        let key = ChatKey::new(store.repo_root(), id).ok()?;
        self.chats.load(&key).ok()
    }

    /// Where a review of agent `id` starts when the client names no commit:
    /// the one its chat kept, while that is still part of the agent's work,
    /// else the fork point.
    pub(crate) fn review_base(
        &self,
        store: &WorktreeStore,
        id: &str,
        range: &ReviewRange,
    ) -> Result<ObjectId, RpcError> {
        let reviewed = self.chat_of(store, id).and_then(|chat| chat.reviewed);
        Self::review_base_for(store, reviewed.as_deref(), range)
    }

    /// Like [`Self::review_base`], using an already-loaded `reviewed` commit
    /// instead of reading the chat file from disk.
    pub(crate) fn review_base_for(
        store: &WorktreeStore,
        reviewed: Option<&str>,
        range: &ReviewRange,
    ) -> Result<ObjectId, RpcError> {
        let reviewed = reviewed
            .filter(|commit| ObjectId::parse(commit).is_ok())
            .filter(|commit| store.is_in_range(commit, range));
        let base = reviewed.unwrap_or(&range.fork);
        ObjectId::parse(base).map_err(err_code(REVIEW_ERROR))
    }

    /// The confined reader of a copy's objects and of those it borrows.
    pub(crate) fn photo_reader(&self, photo: &Photo<'_>) -> Result<GitReader, RpcError> {
        self.reader_spec(photo.objects())
            .and_then(GitReader::open)
            .map_err(err_code(REVIEW_ERROR))
    }

    /// The shared confined reader of `store`'s objects and those it borrows,
    /// owning the objects paths so callers do not borrow `store` across the
    /// reader's lifetime.
    pub(crate) fn shared_store_reader<'a>(
        &'a self,
        store: &WorktreeStore,
    ) -> SharedReader<GitReader, impl Fn() -> Result<GitReader, GitReadError> + 'a> {
        let objects = store.objects();
        let key = objects[0].clone();
        self.cartography.readers.reader(&key, move || {
            GitReader::open(self.reader_spec(objects.clone())?)
        })
    }

    /// The shared confined reader of `objects`, one directory and those it
    /// borrows from. It stays open across calls and is opened again after a
    /// process failure or timeout.
    pub(crate) fn shared_object_reader<'a>(
        &'a self,
        objects: &'a [PathBuf],
    ) -> SharedReader<GitReader, impl Fn() -> Result<GitReader, GitReadError> + 'a> {
        self.cartography.readers.reader(&objects[0], move || {
            GitReader::open(self.reader_spec(objects.to_vec())?)
        })
    }

    fn reader_spec(&self, mut objects: Vec<PathBuf>) -> Result<GitReaderSpec, GitReadError> {
        let own_program = self.own_program.clone().ok_or(GitReadError::NoTrampoline)?;
        let shims = self.collective.data_dir().join(GIT_SHIMS_DIR);
        let lenders = objects.split_off(1);
        let spec = GitReaderSpec::new(own_program, shims, objects.remove(0))?;
        Ok(GitReaderSpec { lenders, ..spec })
    }

    /// Where the indexer helper runs, or why it cannot.
    pub(crate) fn indexer_sandbox(&self) -> Result<IndexerSandbox, String> {
        let own_program = self
            .own_program
            .clone()
            .ok_or("the harness cannot find its own program")?;
        let helper = find_indexer(&own_program)
            .ok_or("the indexer helper is not installed next to the daemon")?;
        let sandboxes = Sandboxes::new(own_program);
        if !sandboxes.available() {
            return Err(SandboxError::NoService.to_string());
        }
        Ok(IndexerSandbox { sandboxes, helper })
    }

    /// The symbol graphs of `trees`, reusing cached committed tree links and
    /// parsing only blobs the shared cache lacks.
    pub(crate) fn graphs(
        &self,
        objects_dir: &Path,
        reader: &mut impl TreeReader,
        trees: [ObjectId; 2],
    ) -> Result<[Arc<SymbolGraph>; 2], String> {
        let [base, head] = self.indexes(objects_dir, reader, trees)?;
        Ok([base.graph(), head.graph()])
    }

    /// The committed tree links of `trees`, as in [`graphs`](Self::graphs).
    pub(crate) fn indexes(
        &self,
        objects_dir: &Path,
        reader: &mut impl TreeReader,
        trees: [ObjectId; 2],
    ) -> Result<[Arc<CommittedLinks>; 2], String> {
        let links_cache = self.cartography.links.for_repo(objects_dir);
        let [base, head] = trees;
        let base = self.index_committed_tree(&links_cache, reader, base)?;
        let head = self.index_committed_tree(&links_cache, reader, head)?;
        Ok([base, head])
    }

    /// Returns cached [`CommittedLinks`] for `tree`, or indexes `tree` and
    /// inserts it into `links_cache` without holding the cache lock across I/O.
    fn index_committed_tree(
        &self,
        links_cache: &SharedTreeLinksCache,
        reader: &mut impl TreeReader,
        tree: ObjectId,
    ) -> Result<Arc<CommittedLinks>, String> {
        if let Some(cached) = links_cache.get(&tree) {
            return Ok(cached);
        }
        let sandbox = self.indexer_sandbox()?;
        let launch = || sandbox.command();
        let index = index_tree_with(
            reader,
            &self.cartography.blobs,
            &launch,
            DEFAULT_BLOB_TIMEOUT,
            tree,
        )
        .map_err(|e| e.to_string())?;
        Ok(links_cache.insert(None, CommittedLinks::from_tree(index)))
    }

    /// The walkthrough of the change between two trees (harness
    /// `docs/walkthrough-design.md` §3), indexed by the confined helper.
    fn walkthrough(
        &self,
        objects_dir: &Path,
        reader: &mut impl TreeReader,
        (base, head): (ObjectId, ObjectId),
        mut files: Vec<ChangedFile>,
        plan: &ReviewPlan,
    ) -> Result<serde_json::Value, String> {
        let [base, head] = self.indexes(objects_dir, reader, [base, head])?;
        for file in &mut files {
            file.build_code = head.index.build_code.contains(&file.path);
        }
        let left_for_merge: Vec<(String, String)> = plan
            .left_out
            .iter()
            .map(|l| (l.path.clone(), l.reason.describe().to_owned()))
            .collect();
        let base_graph = base.graph();
        let head_graph = head.graph();
        Ok(build_flow(&WalkthroughInput {
            base: &base_graph,
            head: &head_graph,
            files: &files,
            held: &left_for_merge,
        }))
    }
}

/// The changed paths of `diff` and how each changed.
fn changed_files(diff: &TreeDiff) -> Vec<ChangedFile> {
    // The files that went and came with each text.
    let mut ends: BTreeMap<ObjectId, [Vec<&str>; 2]> = BTreeMap::new();
    for change in &diff.changes {
        let (blob, end) = match (change.old, change.new) {
            (Some(old), None) => (old, 0),
            (None, Some(new)) => (new, 1),
            _ => continue,
        };
        ends.entry(blob).or_default()[end].push(&change.path);
    }
    // Where a text went is known only when there is one place it can be.
    let same_text = |change: &TreeChange| {
        let [old, new] = ends.get(&change.old.xor(change.new)?)?;
        let ([old], [new]) = (old.as_slice(), new.as_slice()) else {
            return None;
        };
        let other = if change.new.is_some() { old } else { new };
        Some((*other).to_owned())
    };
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
                same_text: same_text(change),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rename is known by its text, unless it could be more than one.
    #[test]
    fn a_text_in_one_new_place_is_a_rename() {
        let blob = |digit: &str| ObjectId::parse(&digit.repeat(40)).ok();
        let change = |path: &str, old: Option<ObjectId>, new: Option<ObjectId>| TreeChange {
            path: path.to_owned(),
            old,
            new,
            replaced: false,
        };
        let diff = TreeDiff {
            changes: vec![
                change("old.toml", blob("a"), None),
                change("new.toml", None, blob("a")),
                change("edited.toml", blob("a"), blob("b")),
                change("empty.txt", blob("c"), None),
                change("one.txt", None, blob("c")),
                change("two.txt", None, blob("c")),
            ],
            ..TreeDiff::default()
        };
        let ends = changed_files(&diff).into_iter().map(|file| file.same_text);
        let some = |path: &str| Some(path.to_owned());
        assert_eq!(
            ends.collect::<Vec<_>>(),
            [some("new.toml"), some("old.toml"), None, None, None, None]
        );
    }
}
