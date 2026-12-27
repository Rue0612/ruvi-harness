//! `review/join`: confined 3-way join for review files whose user copy diverged
//! from the agent's base (`docs/collective-design.md` §8).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::git_reader::{BlobRead, GitReader, ObjectId};
use crate::join::{
    BatchFileSides, ConfinedMergeFile, FileSides, HoldReason, IndexerSymbolParser, JoinOutcome,
    SideObjectIds, SymbolHoldReason, describe_hold_reason, join_file_default,
    join_file_with_oids_default, join_files_default,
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

/// Parameters for `review/join`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewJoinParams {
    /// Path to the repository root.
    repo_path: PathBuf,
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
    Bytes {
        bytes: Vec<u8>,
        oid: Option<ObjectId>,
    },
    TooLarge,
}

impl BlobSide {
    /// Creates an uncommitted byte side with no Git [`ObjectId`].
    pub(crate) fn bytes(bytes: Vec<u8>) -> Self {
        Self::Bytes { bytes, oid: None }
    }

    /// Returns the known Git [`ObjectId`] of this side, if any.
    const fn oid(&self) -> Option<ObjectId> {
        match self {
            Self::Bytes { oid, .. } => *oid,
            Self::Absent | Self::TooLarge => None,
        }
    }
}

/// One file request passed to [`Joiner::join_batch`].
pub(crate) struct JoinSpec<'a> {
    pub path: &'a str,
    pub base: Option<ObjectId>,
    pub current: BlobSide,
    pub other: Option<ObjectId>,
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
        let mut reader = self.object_reader(&store)?;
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
        let specs: Vec<JoinSpec<'_>> = req
            .files
            .iter()
            .map(|file| {
                let &(base, other) = &diff_map[&file.path];
                let current = file.current.as_deref().map_or(BlobSide::Absent, |text| {
                    BlobSide::bytes(text.as_bytes().to_vec())
                });
                JoinSpec {
                    path: &file.path,
                    base,
                    current,
                    other,
                }
            })
            .collect();
        let outcomes = joiner.join_batch(specs)?;
        let results: Vec<Value> = req
            .files
            .iter()
            .zip(outcomes)
            .map(|(file, outcome)| outcome_json(&file.path, outcome))
            .collect();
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
    reader: &mut GitReader,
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
pub(crate) struct Joiner {
    pub reader: GitReader,
    merger: ConfinedMergeFile,
    parser: IndexerSymbolParser,
}

impl Supervisor {
    /// A joiner over the objects `reader` reads.
    pub(crate) fn joiner(&self, reader: GitReader) -> Result<Joiner, RpcError> {
        let trampoline = self
            .trampoline
            .clone()
            .ok_or_else(|| (REVIEW_ERROR, "no sandbox trampoline".to_owned()))?;
        let staging_root = self.collective.data_dir().join(MERGE_STAGING_DIR);
        Ok(Joiner {
            reader,
            merger: ConfinedMergeFile::new(trampoline.clone(), staging_root)
                .map_err(err_code(REVIEW_ERROR))?,
            parser: IndexerSymbolParser::new(trampoline)
                .map_err(err_code(REVIEW_ERROR))?
                .with_cache(self.cartography.blobs.clone()),
        })
    }
}

impl Joiner {
    /// One side of a file, from its blob.
    pub(crate) fn read(&mut self, oid: Option<ObjectId>) -> Result<BlobSide, RpcError> {
        let Some(oid) = oid else {
            return Ok(BlobSide::Absent);
        };
        let read = self.reader.read_blob(oid).map_err(err_code(REVIEW_ERROR))?;
        Ok(match read {
            BlobRead::Bytes(bytes) => BlobSide::Bytes {
                bytes,
                oid: Some(oid),
            },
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

    /// Joins a batch of text/byte files in two phases, sharing one indexer
    /// batch per 16 MiB chunk and [`SharedBlobCache`](crate::cartography::SharedBlobCache).
    pub(crate) fn join_texts_batch(
        &self,
        files: &[BatchFileSides<'_>],
    ) -> Result<Vec<JoinOutcome>, RpcError> {
        join_files_default(files, &self.merger, &self.parser).map_err(err_code(REVIEW_ERROR))
    }

    /// Joins the change of `path` from `base` to `other` into `current`.
    pub(crate) fn join(
        &mut self,
        path: &str,
        base: Option<ObjectId>,
        current: BlobSide,
        other: Option<ObjectId>,
    ) -> Result<JoinOutcome, RpcError> {
        let oids = SideObjectIds {
            base,
            current: current.oid(),
            other,
        };
        let sides = [self.read(base)?, current, self.read(other)?];
        if sides.iter().any(|side| matches!(side, BlobSide::TooLarge)) {
            return Ok(JoinOutcome::Held(HoldReason::TooLarge));
        }
        let [base, current, other] = sides.each_ref().map(blob_bytes);
        let sides = FileSides {
            path,
            base,
            current,
            other,
        };
        join_file_with_oids_default(sides, oids, &self.merger, &self.parser)
            .map_err(err_code(REVIEW_ERROR))
    }

    /// Joins a batch of files in two phases, preserving known Git [`ObjectId`]s
    /// for [`SharedBlobCache`](crate::cartography::SharedBlobCache) lookups.
    pub(crate) fn join_batch(
        &mut self,
        mut specs: Vec<JoinSpec<'_>>,
    ) -> Result<Vec<JoinOutcome>, RpcError> {
        if specs.is_empty() {
            return Ok(Vec::new());
        }
        if specs.len() == 1 {
            let spec = specs.remove(0);
            return Ok(vec![self.join(
                spec.path,
                spec.base,
                spec.current,
                spec.other,
            )?]);
        }
        let mut loaded = Vec::with_capacity(specs.len());
        for spec in specs {
            let oids = SideObjectIds {
                base: spec.base,
                current: spec.current.oid(),
                other: spec.other,
            };
            let base = self.read(spec.base)?;
            let other = self.read(spec.other)?;
            loaded.push((spec.path, [base, spec.current, other], oids));
        }
        let mut outcomes: Vec<Option<JoinOutcome>> = vec![None; loaded.len()];
        let mut batch_indices = Vec::new();
        let mut batch = Vec::new();
        for (idx, (path, sides, oids)) in loaded.iter().enumerate() {
            if sides.iter().any(|side| matches!(side, BlobSide::TooLarge)) {
                outcomes[idx] = Some(JoinOutcome::Held(HoldReason::TooLarge));
                continue;
            }
            let [base, current, other] = sides.each_ref().map(blob_bytes);
            batch_indices.push(idx);
            batch.push(BatchFileSides {
                sides: FileSides {
                    path,
                    base,
                    current,
                    other,
                },
                oids: *oids,
            });
        }
        if !batch.is_empty() {
            let joined = join_files_default(&batch, &self.merger, &self.parser)
                .map_err(err_code(REVIEW_ERROR))?;
            for (idx, outcome) in batch_indices.into_iter().zip(joined) {
                outcomes[idx] = Some(outcome);
            }
        }
        Ok(outcomes
            .into_iter()
            .map(|outcome| outcome.unwrap_or(JoinOutcome::Deleted))
            .collect())
    }
}

fn blob_bytes(side: &BlobSide) -> Option<&[u8]> {
    match side {
        BlobSide::Bytes { bytes, .. } => Some(bytes.as_slice()),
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
