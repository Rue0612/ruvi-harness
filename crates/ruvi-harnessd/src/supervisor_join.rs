//! `review/join`: confined 3-way join for review files whose user copy diverged
//! from the agent's base (`docs/collective-design.md` §8).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::git_reader::{BlobRead, ObjectId, ObjectReader};
use crate::join::{
    ConfinedMergeFile, FileSides, HoldReason, IndexerSymbolParser, JoinOutcome, SymbolHoldReason,
    describe_hold_reason, join_file_default,
};
use crate::review::MAX_REVIEW_FILES;
use crate::supervisor::{
    INVALID_PARAMS, REVIEW_ERROR, RpcError, RpcResult, Supervisor, WORKTREE_ERROR, err_code,
    parse_params,
};
use crate::worktrees::WorktreeStore;

/// Directory under the daemon data dir holding temporary staging directories
/// for confined `git merge-file` runs.
const MERGE_STAGING_DIR: &str = "merge-staging";
/// How many older versions of a file a join tries. Each is a run of git.
const MAX_OLDER_BASES: usize = 8;

/// Parameters for `review/join`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewJoinParams {
    /// Path to the repository root.
    repo_path: PathBuf,
    /// The agent whose work it is.
    id: String,
    /// Commit hash of the review base.
    base: String,
    /// Commit hash of the agent's branch tip.
    head: String,
    /// Diverged files to 3-way join against the user's current text.
    files: Vec<JoinFileRequest>,
}

/// One diverged file sent by the plugin to join against `base..head`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JoinFileRequest {
    /// Path from the root of the repository.
    path: String,
    /// The user's current UTF-8 text (open buffer or disk), or `None` if absent.
    #[serde(default)]
    current: Option<String>,
}

/// One side of a file.
pub(crate) enum BlobSide {
    Absent,
    Bytes(Vec<u8>),
    TooLarge,
}

impl Supervisor {
    /// Runs confined 3-way joins for diverged files present in the `base..head`
    /// diff and answers `{ results: [...] }`.
    pub(crate) fn handle_review_join(&self, params: Value) -> RpcResult {
        let req: ReviewJoinParams = parse_params(params)?;
        let base =
            ObjectId::parse(&req.base).map_err(|err| (INVALID_PARAMS, format!("base: {err}")))?;
        let head =
            ObjectId::parse(&req.head).map_err(|err| (INVALID_PARAMS, format!("head: {err}")))?;
        validate_join_requests(&req.files)?;
        if req.files.is_empty() {
            return Ok(json!({ "results": [] }));
        }
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let range = store
            .review_range(&req.id)
            .map_err(err_code(WORKTREE_ERROR))?;
        let start = ObjectId::parse(&range.fork).map_err(err_code(REVIEW_ERROR))?;
        let mut reader = self.shared_store_reader(&store);
        let diff_map = load_diff_map(&mut reader, base, head)?;
        for file in &req.files {
            if !diff_map.contains_key(&file.path) {
                return Err((
                    INVALID_PARAMS,
                    format!("path not in review diff: {}", file.path),
                ));
            }
        }
        let mut joiner = self.joiner(reader)?;
        let mut results = Vec::with_capacity(req.files.len());
        for file in req.files {
            let &(base_oid, other_oid) = &diff_map[&file.path];
            let outcome = {
                let current = file
                    .current
                    .map_or(BlobSide::Absent, |text| BlobSide::Bytes(text.into_bytes()));
                let blobs = (base_oid, other_oid);
                joiner.join_work(&file.path, blobs, &current, (start, head))?
            };
            results.push(outcome_json(&file.path, outcome));
        }
        Ok(json!({ "results": results }))
    }
}

/// Rejects oversized batches and duplicate paths before touching git or staging.
fn validate_join_requests(files: &[JoinFileRequest]) -> Result<(), RpcError> {
    if files.len() > MAX_REVIEW_FILES {
        return Err((
            INVALID_PARAMS,
            format!(
                "too many files to join: {} (max {MAX_REVIEW_FILES})",
                files.len()
            ),
        ));
    }
    let mut seen = BTreeSet::new();
    for file in files {
        if !seen.insert(file.path.as_str()) {
            return Err((
                INVALID_PARAMS,
                format!("duplicate path in join request: {}", file.path),
            ));
        }
    }
    Ok(())
}

/// Maps each changed path to its `(base_blob, head_blob)` object ids.
type DiffMap = BTreeMap<String, (Option<ObjectId>, Option<ObjectId>)>;

/// Maps every changed path between `base` and `head` to `(base_blob, head_blob)`.
fn load_diff_map(
    reader: &mut impl ObjectReader,
    base: ObjectId,
    head: ObjectId,
) -> Result<DiffMap, RpcError> {
    let base_tree = reader.tree_of(base).map_err(err_code(REVIEW_ERROR))?;
    let head_tree = reader.tree_of(head).map_err(err_code(REVIEW_ERROR))?;
    let diff = reader
        .changed_files(base_tree, head_tree)
        .map_err(err_code(REVIEW_ERROR))?;
    Ok(diff
        .changes
        .into_iter()
        .map(|change| (change.path, (change.old, change.new)))
        .collect())
}

/// Joins files between versions kept in one repository and texts.
pub(crate) struct Joiner<R> {
    pub reader: R,
    merger: ConfinedMergeFile,
    parser: IndexerSymbolParser,
}

impl Supervisor {
    /// A joiner over the objects `reader` reads.
    pub(crate) fn joiner<R: ObjectReader>(&self, reader: R) -> Result<Joiner<R>, RpcError> {
        let own_program = self.own_program.clone().ok_or_else(|| {
            (
                REVIEW_ERROR,
                "the harness cannot find its own program".to_owned(),
            )
        })?;
        let staging_root = self.collective.data_dir().join(MERGE_STAGING_DIR);
        Ok(Joiner {
            reader,
            merger: ConfinedMergeFile::new(own_program.clone(), staging_root)
                .map_err(err_code(REVIEW_ERROR))?,
            parser: IndexerSymbolParser::new(own_program).map_err(err_code(REVIEW_ERROR))?,
        })
    }
}

impl<R: ObjectReader> Joiner<R> {
    /// One side of a file, from its blob.
    pub(crate) fn read(&mut self, oid: Option<ObjectId>) -> Result<BlobSide, RpcError> {
        let Some(oid) = oid else {
            return Ok(BlobSide::Absent);
        };
        let read = self.reader.read_blob(oid).map_err(err_code(REVIEW_ERROR))?;
        Ok(match read {
            BlobRead::Bytes(bytes) => BlobSide::Bytes(bytes),
            BlobRead::TooLarge { .. } => BlobSide::TooLarge,
        })
    }

    /// Joins the change of `path` from `base` to `other` into `current`, all
    /// texts.
    pub(crate) fn join_texts(
        &self,
        path: &str,
        [base, current, other]: [Option<&str>; 3],
    ) -> Result<JoinOutcome, RpcError> {
        let sides = FileSides {
            path,
            base: base.map(str::as_bytes),
            current: current.map(str::as_bytes),
            other: other.map(str::as_bytes),
        };
        join_file_default(sides, &self.merger, &self.parser).map_err(err_code(REVIEW_ERROR))
    }

    /// Joins the change of `path` from `base` to `other` into `current`, as
    /// [`Self::join`] does. `base` may hold a change that the user rejected
    /// or did not answer yet: `current` does not have it, so nothing that
    /// touches it joins. Then a version from before it is the base (decision
    /// 0124), the newest one that joins. The versions are those of the
    /// agent's commits after `start`, up to `tip`, which has `other`.
    pub(crate) fn join_work(
        &mut self,
        path: &str,
        (base, other): (Option<ObjectId>, Option<ObjectId>),
        current: &BlobSide,
        (start, tip): (ObjectId, ObjectId),
    ) -> Result<JoinOutcome, RpcError> {
        let first = self.join(path, base, current, other)?;
        if !matches!(&first, JoinOutcome::Held(reason) if may_join_older(reason)) {
            return Ok(first);
        }
        let history = self.reader.history_since(start, tip);
        let versions = history
            .map_err(err_code(REVIEW_ERROR))?
            .into_iter()
            .filter_map(|diff| diff.changes.into_iter().find(|c| c.path == path))
            .map(|change| change.old);
        for older in older_bases(versions, [base, other]) {
            let outcome = self.join(path, older, current, other)?;
            if !matches!(outcome, JoinOutcome::Held(_)) {
                return Ok(outcome);
            }
        }
        Ok(first)
    }

    /// Joins the change of `path` from `base` to `other` into `current`.
    pub(crate) fn join(
        &mut self,
        path: &str,
        base: Option<ObjectId>,
        current: &BlobSide,
        other: Option<ObjectId>,
    ) -> Result<JoinOutcome, RpcError> {
        let (base, other) = (self.read(base)?, self.read(other)?);
        let sides = [&base, current, &other];
        if sides.iter().any(|side| matches!(side, BlobSide::TooLarge)) {
            return Ok(JoinOutcome::Held(HoldReason::TooLarge));
        }
        let [base, current, other] = sides.map(blob_bytes);
        let sides = FileSides {
            path,
            base,
            current,
            other,
        };
        join_file_default(sides, &self.merger, &self.parser).map_err(err_code(REVIEW_ERROR))
    }
}

/// Whether an older version may join where this one was held.
fn may_join_older(reason: &HoldReason) -> bool {
    match reason {
        HoldReason::BothAdded
        | HoldReason::DeleteModifyConflict
        | HoldReason::LineConflict
        | HoldReason::SymbolCheck(_) => true,
        HoldReason::Binary | HoldReason::TooLarge => false,
    }
}

/// The distinct `versions` that aren't in `known`, at most
/// [`MAX_OLDER_BASES`]: the newest, and the one the work started from.
fn older_bases(
    versions: impl Iterator<Item = Option<ObjectId>>,
    known: [Option<ObjectId>; 2],
) -> Vec<Option<ObjectId>> {
    let mut seen: Vec<Option<ObjectId>> = known.to_vec();
    for version in versions {
        if !seen.contains(&version) {
            seen.push(version);
        }
    }
    let mut older = seen.split_off(known.len());
    if older.len() > MAX_OLDER_BASES {
        older.drain(MAX_OLDER_BASES - 1..older.len() - 1);
    }
    older
}

fn blob_bytes(side: &BlobSide) -> Option<&[u8]> {
    match side {
        BlobSide::Bytes(bytes) => Some(bytes.as_slice()),
        BlobSide::Absent | BlobSide::TooLarge => None,
    }
}

fn outcome_json(path: &str, outcome: JoinOutcome) -> Value {
    match outcome {
        JoinOutcome::Joined { text, both_sides } => json!({
            "path": path,
            "outcome": "joined",
            "text": text,
            "bothSides": both_sides,
        }),
        JoinOutcome::Deleted => json!({
            "path": path,
            "outcome": "deleted",
        }),
        JoinOutcome::Held(reason) => json!({
            "path": path,
            "outcome": "held",
            "reason": hold_reason_code(&reason),
            "detail": describe_hold_reason(&reason),
        }),
    }
}

fn hold_reason_code(reason: &HoldReason) -> &'static str {
    match reason {
        HoldReason::BothAdded => "both_added",
        HoldReason::DeleteModifyConflict => "delete_modify_conflict",
        HoldReason::Binary => "binary",
        HoldReason::TooLarge => "too_large",
        HoldReason::LineConflict => "line_conflict",
        HoldReason::SymbolCheck(SymbolHoldReason::ParseFailed { .. }) => "symbol_parse_failed",
        HoldReason::SymbolCheck(SymbolHoldReason::AmbiguousSymbol { .. }) => "symbol_ambiguous",
        HoldReason::SymbolCheck(SymbolHoldReason::HashMismatch { .. }) => "symbol_hash_mismatch",
        HoldReason::SymbolCheck(SymbolHoldReason::DeleteModifyConflict { .. }) => {
            "symbol_delete_modify_conflict"
        }
    }
}
