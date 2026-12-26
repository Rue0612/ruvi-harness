//! Confined 3-way file join with Rust AST symbol verification
//! (`docs/collective-design.md` §8).
//!
//! Each file is joined from `(base, current, other)` by running `git merge-file`
//! confined inside `bwrap --unshare-all` and Landlock, completely outside any
//! Git repository ([`ConfinedMergeFile`]). For Rust files (`.rs`), all four
//! sides `(base, current, other, joined)` are parsed by the confined
//! `ruvi-harness-indexer` helper ([`IndexerSymbolParser`]) and verified with
//! [`check_parsed_symbols`]: every symbol must keep the `sha256-ast1` hash of
//! the sole side that changed or kept it, symbols edited on both sides are
//! joined and explicitly marked, and any parse failure, ambiguity, or mismatch
//! fails closed by holding the file for manual merge.

mod describe;
#[cfg(test)]
mod edge_tests;
mod indexer;
mod merge_file;
#[cfg(test)]
mod tests;

use collective::cartography::join_check::check_parsed_symbols;
pub use collective::cartography::join_check::{
    JoinSide, MarkedSymbol, SymbolCheckOutcome, SymbolHoldReason,
};
use collective::cartography::symbol::FileSymbols;
use serde::{Deserialize, Serialize};

pub(crate) use self::describe::describe_hold_reason;
pub use self::indexer::IndexerSymbolParser;
pub use self::merge_file::{
    ConfinedMergeFile, DEFAULT_MERGE_TIMEOUT, MERGE_CPU_SECS, MergeFileSandbox,
};
use crate::cartography::{IndexerError, RUST_SOURCE_SUFFIX};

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
}

/// Joins one file with [`DEFAULT_MAX_JOIN_BYTES`] as the per-file size cap.
pub fn join_file_default(
    sides: FileSides<'_>,
    merger: &dyn LineMerger,
    parser: &dyn SymbolParser,
) -> Result<JoinOutcome, JoinError> {
    join_file(sides, merger, parser, DEFAULT_MAX_JOIN_BYTES)
}

/// Performs a fail-closed 3-way join for one file.
///
/// Enforces pre-merge holds (`BothAdded`, `DeleteModifyConflict`, `TooLarge`,
/// `Binary`), single-side fast paths, confined 3-way line merge when both sides
/// changed, post-merge size/UTF-8 checks, and `sha256-ast1` symbol verification
/// for `.rs` files.
pub fn join_file(
    sides: FileSides<'_>,
    merger: &dyn LineMerger,
    parser: &dyn SymbolParser,
    max_bytes: usize,
) -> Result<JoinOutcome, JoinError> {
    validate_repo_path(sides.path)?;
    match (sides.base, sides.current, sides.other) {
        (_, None, None) => Ok(JoinOutcome::Deleted),
        (None, Some(_), Some(_)) => Ok(JoinOutcome::Held(HoldReason::BothAdded)),
        (None, Some(bytes), None) | (None, None, Some(bytes)) => {
            Ok(match validate_text(bytes, max_bytes) {
                Ok(text) => JoinOutcome::Joined {
                    text: text.to_owned(),
                    both_sides: Vec::new(),
                },
                Err(reason) => JoinOutcome::Held(reason),
            })
        }
        (Some(base), None, Some(side)) | (Some(base), Some(side), None) => {
            if side == base {
                Ok(JoinOutcome::Deleted)
            } else {
                Ok(JoinOutcome::Held(HoldReason::DeleteModifyConflict))
            }
        }
        (Some(base), Some(current), Some(other)) => {
            join_three_way(sides.path, base, current, other, merger, parser, max_bytes)
        }
    }
}

/// Validates that `path` is a safe repo-relative path using `collective`'s
/// canonical [`FileSymbols`] path rules.
fn validate_repo_path(path: &str) -> Result<(), JoinError> {
    let _ = FileSymbols::new(path.to_owned(), Vec::new())
        .map_err(|err| JoinError::InvalidPath(err.to_string()))?;
    Ok(())
}

fn join_three_way(
    path: &str,
    base: &[u8],
    current: &[u8],
    other: &[u8],
    merger: &dyn LineMerger,
    parser: &dyn SymbolParser,
    max_bytes: usize,
) -> Result<JoinOutcome, JoinError> {
    let base_text = match validate_text(base, max_bytes) {
        Ok(text) => text,
        Err(reason) => return Ok(JoinOutcome::Held(reason)),
    };
    let current_text = match validate_text(current, max_bytes) {
        Ok(text) => text,
        Err(reason) => return Ok(JoinOutcome::Held(reason)),
    };
    let other_text = match validate_text(other, max_bytes) {
        Ok(text) => text,
        Err(reason) => return Ok(JoinOutcome::Held(reason)),
    };

    if current == base && other == base {
        return Ok(JoinOutcome::Joined {
            text: base_text.to_owned(),
            both_sides: Vec::new(),
        });
    }
    if other == base {
        return Ok(JoinOutcome::Joined {
            text: current_text.to_owned(),
            both_sides: Vec::new(),
        });
    }
    if current == base {
        return Ok(JoinOutcome::Joined {
            text: other_text.to_owned(),
            both_sides: Vec::new(),
        });
    }

    let merged_text = if current == other {
        current_text.to_owned()
    } else {
        match merger.merge_3way(base, current, other)? {
            LineMergeOutcome::Conflict => return Ok(JoinOutcome::Held(HoldReason::LineConflict)),
            LineMergeOutcome::TooLarge => return Ok(JoinOutcome::Held(HoldReason::TooLarge)),
            LineMergeOutcome::Clean(bytes) => match validate_text(&bytes, max_bytes) {
                Ok(text) => text.to_owned(),
                Err(reason) => return Ok(JoinOutcome::Held(reason)),
            },
        }
    };

    if !path.ends_with(RUST_SOURCE_SUFFIX) {
        return Ok(JoinOutcome::Joined {
            text: merged_text,
            both_sides: Vec::new(),
        });
    }

    let [base_sym, current_sym, other_sym, joined_sym] =
        parser.parse_four_sides(path, [base, current, other, merged_text.as_bytes()])?;
    Ok(
        match check_parsed_symbols(
            base_sym.as_ref(),
            current_sym.as_ref(),
            other_sym.as_ref(),
            joined_sym.as_ref(),
        ) {
            SymbolCheckOutcome::Clean => JoinOutcome::Joined {
                text: merged_text,
                both_sides: Vec::new(),
            },
            SymbolCheckOutcome::Marked { both_sides } => JoinOutcome::Joined {
                text: merged_text,
                both_sides,
            },
            SymbolCheckOutcome::Hold(reason) => JoinOutcome::Held(HoldReason::SymbolCheck(reason)),
        },
    )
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
