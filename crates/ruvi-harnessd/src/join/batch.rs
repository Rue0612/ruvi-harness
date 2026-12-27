//! Single-file and two-phase batched 3-way joins with Git
//! [`ObjectId`](crate::git_reader::ObjectId) forwarding for
//! [`SharedBlobCache`](crate::cartography::SharedBlobCache).

use collective::cartography::join_check::check_parsed_symbols;
use collective::cartography::symbol::FileSymbols;

use super::{
    BatchFileSides, BlobInput, DEFAULT_MAX_JOIN_BYTES, FileSides, HoldReason, JoinError,
    JoinOutcome, LineMergeOutcome, LineMerger, SideObjectIds, SymbolCheckOutcome, SymbolParser,
    validate_repo_path, validate_text,
};
use crate::cartography::{IndexerError, MAX_BATCH_BYTES, RUST_SOURCE_SUFFIX};

/// Joins one file with [`DEFAULT_MAX_JOIN_BYTES`] as the per-file size cap.
pub fn join_file_default(
    sides: FileSides<'_>,
    merger: &dyn LineMerger,
    parser: &dyn SymbolParser,
) -> Result<JoinOutcome, JoinError> {
    join_file(sides, merger, parser, DEFAULT_MAX_JOIN_BYTES)
}

/// Joins one file with known Git [`SideObjectIds`] and
/// [`DEFAULT_MAX_JOIN_BYTES`] as the per-file size cap.
pub fn join_file_with_oids_default(
    sides: FileSides<'_>,
    oids: SideObjectIds,
    merger: &dyn LineMerger,
    parser: &dyn SymbolParser,
) -> Result<JoinOutcome, JoinError> {
    join_file_with_oids(sides, oids, merger, parser, DEFAULT_MAX_JOIN_BYTES)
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
    join_file_with_oids(sides, SideObjectIds::default(), merger, parser, max_bytes)
}

/// Performs a fail-closed 3-way join for one file, forwarding known Git
/// [`SideObjectIds`] to `parser` so cached blobs avoid re-parsing.
pub fn join_file_with_oids(
    sides: FileSides<'_>,
    oids: SideObjectIds,
    merger: &dyn LineMerger,
    parser: &dyn SymbolParser,
    max_bytes: usize,
) -> Result<JoinOutcome, JoinError> {
    validate_repo_path(sides.path)?;
    match phase1_join_file(sides, merger, max_bytes)? {
        Phase1Outcome::Done(outcome) => Ok(outcome),
        Phase1Outcome::PendingRust { merged_text } => {
            let (Some(base), Some(current), Some(other)) = (sides.base, sides.current, sides.other)
            else {
                return Ok(JoinOutcome::Joined {
                    text: merged_text,
                    both_sides: Vec::new(),
                });
            };
            let inputs = [
                BlobInput {
                    path: sides.path,
                    bytes: base,
                    oid: oids.base,
                },
                BlobInput {
                    path: sides.path,
                    bytes: current,
                    oid: oids.current,
                },
                BlobInput {
                    path: sides.path,
                    bytes: other,
                    oid: oids.other,
                },
                BlobInput {
                    path: sides.path,
                    bytes: merged_text.as_bytes(),
                    oid: None,
                },
            ];
            let parsed = parser.parse_blobs(&inputs)?;
            let four: [Option<FileSymbols>; 4] = parsed.try_into().map_err(|_| {
                JoinError::Indexer(IndexerError::NoHello(
                    "unexpected answer count from indexer".to_owned(),
                ))
            })?;
            Ok(finalize_rust_outcome(merged_text, four))
        }
    }
}

/// Joins a batch of files with [`DEFAULT_MAX_JOIN_BYTES`] as the per-file size cap.
pub fn join_files_default(
    files: &[BatchFileSides<'_>],
    merger: &dyn LineMerger,
    parser: &dyn SymbolParser,
) -> Result<Vec<JoinOutcome>, JoinError> {
    join_files(files, merger, parser, DEFAULT_MAX_JOIN_BYTES)
}

/// Performs fail-closed 3-way joins for a batch of files in two phases.
///
/// Phase 1 validates every path, resolves fast paths (absent, identical,
/// single-side changed, binary, oversized, non-`.rs`), and runs 3-way line
/// merges for files changed on both sides.
///
/// Phase 2 flushes pending `.rs` symbol checks through
/// [`SymbolParser::parse_blobs`] in chunks bounded by [`MAX_BATCH_BYTES`] and
/// runs [`check_parsed_symbols`] for every pending Rust file in original order.
pub fn join_files(
    files: &[BatchFileSides<'_>],
    merger: &dyn LineMerger,
    parser: &dyn SymbolParser,
    max_bytes: usize,
) -> Result<Vec<JoinOutcome>, JoinError> {
    join_files_with_batch_limit(files, merger, parser, max_bytes, MAX_BATCH_BYTES)
}

pub(crate) fn join_files_with_batch_limit(
    files: &[BatchFileSides<'_>],
    merger: &dyn LineMerger,
    parser: &dyn SymbolParser,
    max_bytes: usize,
    max_batch_bytes: usize,
) -> Result<Vec<JoinOutcome>, JoinError> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    for file in files {
        validate_repo_path(file.sides.path)?;
    }

    let mut outcomes: Vec<Option<JoinOutcome>> = vec![None; files.len()];
    let mut pending: Vec<(usize, String)> = Vec::new();
    let mut pending_bytes = 0usize;
    for (idx, file) in files.iter().enumerate() {
        match phase1_join_file(file.sides, merger, max_bytes)? {
            Phase1Outcome::Done(outcome) => outcomes[idx] = Some(outcome),
            Phase1Outcome::PendingRust { merged_text } => {
                let entry_bytes = pending_rust_bytes(file.sides, &merged_text);
                if !pending.is_empty()
                    && pending_bytes.saturating_add(entry_bytes) > max_batch_bytes
                {
                    verify_pending_rust(files, &mut outcomes, &mut pending, parser)?;
                    pending_bytes = 0;
                }
                pending_bytes = pending_bytes.saturating_add(entry_bytes);
                pending.push((idx, merged_text));
                if pending_bytes >= max_batch_bytes {
                    verify_pending_rust(files, &mut outcomes, &mut pending, parser)?;
                    pending_bytes = 0;
                }
            }
        }
    }

    if !pending.is_empty() {
        verify_pending_rust(files, &mut outcomes, &mut pending, parser)?;
    }

    Ok(outcomes
        .into_iter()
        .map(|outcome| outcome.unwrap_or(JoinOutcome::Deleted))
        .collect())
}

fn pending_rust_bytes(sides: FileSides<'_>, merged_text: &str) -> usize {
    sides
        .base
        .map_or(0, <[u8]>::len)
        .saturating_add(sides.current.map_or(0, <[u8]>::len))
        .saturating_add(sides.other.map_or(0, <[u8]>::len))
        .saturating_add(merged_text.len())
}

fn verify_pending_rust(
    files: &[BatchFileSides<'_>],
    outcomes: &mut [Option<JoinOutcome>],
    pending: &mut Vec<(usize, String)>,
    parser: &dyn SymbolParser,
) -> Result<(), JoinError> {
    let mut inputs = Vec::with_capacity(pending.len() * 4);
    for (idx, merged_text) in pending.iter() {
        let file = &files[*idx];
        if let (Some(base), Some(current), Some(other)) =
            (file.sides.base, file.sides.current, file.sides.other)
        {
            inputs.push(BlobInput {
                path: file.sides.path,
                bytes: base,
                oid: file.oids.base,
            });
            inputs.push(BlobInput {
                path: file.sides.path,
                bytes: current,
                oid: file.oids.current,
            });
            inputs.push(BlobInput {
                path: file.sides.path,
                bytes: other,
                oid: file.oids.other,
            });
            inputs.push(BlobInput {
                path: file.sides.path,
                bytes: merged_text.as_bytes(),
                oid: None,
            });
        }
    }
    let parsed = parser.parse_blobs(&inputs)?;
    if parsed.len() != pending.len() * 4 {
        return Err(JoinError::Indexer(IndexerError::NoHello(
            "unexpected answer count from indexer".to_owned(),
        )));
    }
    let mut parsed_iter = parsed.into_iter();
    for (idx, merged_text) in pending.drain(..) {
        let four = [
            parsed_iter.next().flatten(),
            parsed_iter.next().flatten(),
            parsed_iter.next().flatten(),
            parsed_iter.next().flatten(),
        ];
        outcomes[idx] = Some(finalize_rust_outcome(merged_text, four));
    }
    Ok(())
}

/// Result of Phase 1 (pre-merge checks, fast paths, and 3-way line merge).
enum Phase1Outcome {
    Done(JoinOutcome),
    PendingRust { merged_text: String },
}

fn phase1_join_file(
    sides: FileSides<'_>,
    merger: &dyn LineMerger,
    max_bytes: usize,
) -> Result<Phase1Outcome, JoinError> {
    match (sides.base, sides.current, sides.other) {
        (_, None, None) => Ok(Phase1Outcome::Done(JoinOutcome::Deleted)),
        (None, Some(_), Some(_)) => Ok(Phase1Outcome::Done(JoinOutcome::Held(
            HoldReason::BothAdded,
        ))),
        (None, Some(bytes), None) | (None, None, Some(bytes)) => {
            Ok(Phase1Outcome::Done(match validate_text(bytes, max_bytes) {
                Ok(text) => JoinOutcome::Joined {
                    text: text.to_owned(),
                    both_sides: Vec::new(),
                },
                Err(reason) => JoinOutcome::Held(reason),
            }))
        }
        (Some(base), None, Some(side)) | (Some(base), Some(side), None) => {
            if side == base {
                Ok(Phase1Outcome::Done(JoinOutcome::Deleted))
            } else {
                Ok(Phase1Outcome::Done(JoinOutcome::Held(
                    HoldReason::DeleteModifyConflict,
                )))
            }
        }
        (Some(base), Some(current), Some(other)) => {
            phase1_three_way(sides.path, base, current, other, merger, max_bytes)
        }
    }
}

fn phase1_three_way(
    path: &str,
    base: &[u8],
    current: &[u8],
    other: &[u8],
    merger: &dyn LineMerger,
    max_bytes: usize,
) -> Result<Phase1Outcome, JoinError> {
    let base_text = match validate_text(base, max_bytes) {
        Ok(text) => text,
        Err(reason) => return Ok(Phase1Outcome::Done(JoinOutcome::Held(reason))),
    };
    let current_text = match validate_text(current, max_bytes) {
        Ok(text) => text,
        Err(reason) => return Ok(Phase1Outcome::Done(JoinOutcome::Held(reason))),
    };
    let other_text = match validate_text(other, max_bytes) {
        Ok(text) => text,
        Err(reason) => return Ok(Phase1Outcome::Done(JoinOutcome::Held(reason))),
    };

    if current == base && other == base {
        return Ok(Phase1Outcome::Done(JoinOutcome::Joined {
            text: base_text.to_owned(),
            both_sides: Vec::new(),
        }));
    }
    if other == base {
        return Ok(Phase1Outcome::Done(JoinOutcome::Joined {
            text: current_text.to_owned(),
            both_sides: Vec::new(),
        }));
    }
    if current == base {
        return Ok(Phase1Outcome::Done(JoinOutcome::Joined {
            text: other_text.to_owned(),
            both_sides: Vec::new(),
        }));
    }

    let merged_text = if current == other {
        current_text.to_owned()
    } else {
        match merger.merge_3way(base, current, other)? {
            LineMergeOutcome::Conflict => {
                return Ok(Phase1Outcome::Done(JoinOutcome::Held(
                    HoldReason::LineConflict,
                )));
            }
            LineMergeOutcome::TooLarge => {
                return Ok(Phase1Outcome::Done(JoinOutcome::Held(HoldReason::TooLarge)));
            }
            LineMergeOutcome::Clean(bytes) => match validate_text(&bytes, max_bytes) {
                Ok(text) => text.to_owned(),
                Err(reason) => return Ok(Phase1Outcome::Done(JoinOutcome::Held(reason))),
            },
        }
    };

    if !path.ends_with(RUST_SOURCE_SUFFIX) {
        return Ok(Phase1Outcome::Done(JoinOutcome::Joined {
            text: merged_text,
            both_sides: Vec::new(),
        }));
    }

    Ok(Phase1Outcome::PendingRust { merged_text })
}

fn finalize_rust_outcome(
    merged_text: String,
    [base_sym, current_sym, other_sym, joined_sym]: [Option<FileSymbols>; 4],
) -> JoinOutcome {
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
    }
}
