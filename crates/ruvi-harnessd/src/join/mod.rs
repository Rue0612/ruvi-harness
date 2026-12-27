//! Confined 3-way file join with Rust AST symbol verification
//! (`docs/collective-design.md` §8).
//!
//! Each file is joined from `(base, current, other)` by running `git merge-file`
//! confined inside `bwrap --unshare-all` and Landlock, completely outside any
//! Git repository ([`ConfinedMergeFile`]). For Rust files (`.rs`), all four
//! sides `(base, current, other, joined)` are parsed by the confined
//! `ruvi-harness-indexer` helper ([`IndexerSymbolParser`]) and verified with
//! [`collective::cartography::join_check::check_parsed_symbols`]: every symbol must keep the `sha256-ast1` hash of
//! the sole side that changed or kept it, symbols edited on both sides are
//! joined and explicitly marked, and any parse failure, ambiguity, or mismatch
//! fails closed by holding the file for manual merge.

mod batch;
#[cfg(test)]
mod batch_tests;
#[cfg(test)]
mod bench_tests;
mod describe;
#[cfg(test)]
mod edge_tests;
mod indexer;
#[cfg(test)]
mod indexer_tests;
mod merge_file;
#[cfg(test)]
mod tests;

pub use collective::cartography::join_check::{
    JoinSide, MarkedSymbol, SymbolCheckOutcome, SymbolHoldReason,
};
use collective::cartography::symbol::FileSymbols;
use serde::{Deserialize, Serialize};

pub use self::batch::{
    join_file, join_file_default, join_file_with_oids, join_file_with_oids_default, join_files,
    join_files_default,
};
pub(crate) use self::describe::describe_hold_reason;
pub use self::indexer::IndexerSymbolParser;
pub use self::merge_file::{
    ConfinedMergeFile, DEFAULT_MERGE_TIMEOUT, MERGE_CPU_SECS, MergeFileSandbox,
};
use crate::cartography::IndexerError;
use crate::git_reader::ObjectId;

/// Default per-file byte limit for 3-way joins (matches `MAX_BLOB_BYTES`, 4 MiB).
pub const DEFAULT_MAX_JOIN_BYTES: usize = collective::cartography::wire::MAX_BLOB_BYTES as usize;

/// The three versions of one file participating in a 3-way join.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileSides<'a> {
    /// Repo-relative file path; `.rs` paths undergo AST symbol verification.
    pub path: &'a str,
    /// Common ancestor bytes (`None` if the file did not exist at fork).
    pub base: Option<&'a [u8]>,
    /// Current bytes (accepted line or user buffer; `None` if absent/deleted).
    pub current: Option<&'a [u8]>,
    /// Incoming bytes (for example an agent's worktree; `None` if absent/deleted).
    pub other: Option<&'a [u8]>,
}

/// Known Git blob object ids for the three input sides of a file join.
///
/// Sides backed by a known Git [`ObjectId`] can hit and populate
/// [`SharedBlobCache`](crate::cartography::SharedBlobCache) during Rust symbol
/// verification. Uncommitted buffers (`current` from an editor or the merged
/// output) leave their id as `None` so transient text never evicts committed
/// repository blobs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SideObjectIds {
    /// Blob id of `base`, when read from Git.
    pub base: Option<ObjectId>,
    /// Blob id of `current`, when read from Git.
    pub current: Option<ObjectId>,
    /// Blob id of `other`, when read from Git.
    pub other: Option<ObjectId>,
}

/// One Rust source blob to parse, with an optional Git [`ObjectId`] for
/// [`SharedBlobCache`](crate::cartography::SharedBlobCache) lookup and
/// insertion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlobInput<'a> {
    /// Repo-relative file path.
    pub path: &'a str,
    /// UTF-8 source bytes.
    pub bytes: &'a [u8],
    /// Known Git blob id, or `None` for transient/uncommitted buffers.
    pub oid: Option<ObjectId>,
}

/// One file participating in a batched 3-way join.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatchFileSides<'a> {
    /// The file path and three side byte slices.
    pub sides: FileSides<'a>,
    /// Optional Git blob ids for cacheable sides.
    pub oids: SideObjectIds,
}

/// Why a file was held for manual merge instead of auto-joined (fail closed).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HoldReason {
    /// Both sides added a new file at the same path (`base` is absent).
    BothAdded,
    /// One side deleted the file while the other modified it.
    DeleteModifyConflict,
    /// A present side (or merged output) contains a NUL byte or is not valid
    /// UTF-8.
    Binary,
    /// A present side (or merged output) exceeds the configured byte limit.
    TooLarge,
    /// The 3-way line merge reported overlapping conflicts.
    LineConflict,
    /// The Rust AST symbol check refused the line merge.
    SymbolCheck(SymbolHoldReason),
}

/// Outcome of attempting to 3-way join one file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum JoinOutcome {
    /// The file joined cleanly (with optional dual-edited Rust symbols marked).
    Joined {
        /// Resulting UTF-8 file text.
        text: String,
        /// Rust symbols edited on both sides, sorted deterministically.
        both_sides: Vec<MarkedSymbol>,
    },
    /// The file is cleanly deleted (deleted on one side and untouched on the
    /// other, or deleted on both).
    Deleted,
    /// The file could not be safely auto-joined and is held for the user.
    Held(HoldReason),
}

/// Result of running a 3-way line merge over `(base, current, other)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineMergeOutcome {
    /// Line merge succeeded with zero conflicts.
    Clean(Vec<u8>),
    /// Line merge reported one or more conflicting hunks.
    Conflict,
    /// Merged output exceeded the merger's stdout byte cap.
    TooLarge,
}

/// Infrastructure errors when running the joiner or parser helpers.
#[derive(Debug, thiserror::Error)]
pub enum JoinError {
    /// `git` executable could not be found in `$PATH`.
    #[error("git executable not found in PATH")]
    GitNotFound,
    /// `bwrap` executable could not be found in `$PATH`.
    #[error("bubblewrap (bwrap) executable not found in PATH")]
    BubblewrapNotFound,
    /// `ruvi-harness-indexer` executable was not found next to the daemon.
    #[error("ruvi-harness-indexer executable not found next to daemon")]
    IndexerNotFound,
    /// File path failed repo-relative path validation.
    #[error("invalid repo-relative path: {0}")]
    InvalidPath(String),
    /// Creating or writing the private merge staging directory failed.
    #[error("merge staging directory error: {0}")]
    Staging(#[source] std::io::Error),
    /// Spawning the confined merge process failed.
    #[error("cannot start confined git merge-file: {0}")]
    MergeSpawn(#[source] std::io::Error),
    /// The confined merge process exceeded its wall-clock deadline.
    #[error("confined git merge-file timed out")]
    MergeTimeout,
    /// The confined merge process failed (sandbox error, signal, or git error).
    #[error("confined git merge-file failed: {detail}")]
    MergeFailed {
        /// Exit status and stderr summary.
        detail: String,
    },
    /// The confined Rust parser helper failed to start or was incompatible.
    #[error(transparent)]
    Indexer(#[from] IndexerError),
}

/// Performs a 3-way line merge on `(base, current, other)` bytes.
///
/// Production code always uses [`ConfinedMergeFile`] (confined `bwrap` +
/// `git merge-file -p` outside any repository).
pub trait LineMerger {
    /// Runs a 3-way line merge of `current` and `other` against `base`.
    fn merge_3way(
        &self,
        base: &[u8],
        current: &[u8],
        other: &[u8],
    ) -> Result<LineMergeOutcome, JoinError>;
}

/// Extracts validated `sha256-ast1` symbols for Rust source files.
///
/// Production code always uses [`IndexerSymbolParser`] backed by the confined
/// `ruvi-harness-indexer` helper (`AGENTS.md` rule 4).
pub trait SymbolParser {
    /// Parses one Rust source file, returning `Ok(None)` when the parser
    /// skips or refuses the file (fail closed).
    fn parse_rust_file(&self, path: &str, bytes: &[u8]) -> Result<Option<FileSymbols>, JoinError>;

    /// Parses all four sides `(base, current, other, joined)` of one Rust file.
    ///
    /// Subprocess-backed implementations override this to index all four blobs
    /// in a single confined helper run.
    fn parse_four_sides(
        &self,
        path: &str,
        sides: [&[u8]; 4],
    ) -> Result<[Option<FileSymbols>; 4], JoinError> {
        Ok([
            self.parse_rust_file(path, sides[0])?,
            self.parse_rust_file(path, sides[1])?,
            self.parse_rust_file(path, sides[2])?,
            self.parse_rust_file(path, sides[3])?,
        ])
    }

    /// Parses a batch of Rust source blobs, returning one `Option<FileSymbols>`
    /// per input blob in the same order.
    ///
    /// Subprocess-backed implementations override this to query
    /// [`SharedBlobCache`](crate::cartography::SharedBlobCache), deduplicate
    /// uncached blobs, and flush them in bounded chunks through `index_blobs`.
    fn parse_blobs(&self, blobs: &[BlobInput<'_>]) -> Result<Vec<Option<FileSymbols>>, JoinError> {
        if let [b0, b1, b2, b3] = blobs
            && b0.path == b1.path
            && b0.path == b2.path
            && b0.path == b3.path
        {
            return Ok(self
                .parse_four_sides(b0.path, [b0.bytes, b1.bytes, b2.bytes, b3.bytes])?
                .into_iter()
                .collect());
        }
        blobs
            .iter()
            .map(|blob| self.parse_rust_file(blob.path, blob.bytes))
            .collect()
    }
}

/// Validates that `path` is a safe repo-relative path using `collective`'s
/// canonical [`FileSymbols`] path rules.
fn validate_repo_path(path: &str) -> Result<(), JoinError> {
    let _ = FileSymbols::new(path.to_owned(), Vec::new())
        .map_err(|err| JoinError::InvalidPath(err.to_string()))?;
    Ok(())
}

/// Validates size limit, binary NUL bytes, and UTF-8 encoding.
fn validate_text(bytes: &[u8], max_bytes: usize) -> Result<&str, HoldReason> {
    if bytes.len() > max_bytes {
        return Err(HoldReason::TooLarge);
    }
    if bytes.contains(&0) {
        return Err(HoldReason::Binary);
    }
    std::str::from_utf8(bytes).map_err(|_| HoldReason::Binary)
}
