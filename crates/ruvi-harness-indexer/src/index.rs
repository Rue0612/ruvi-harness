//! One blob in, one [`BlobResult`] out: the pure core the stdin loop wraps.

use collective::cartography::refs::{FileRefs, validate_refs};
use collective::cartography::symbol::{SymbolRecord, validate_records};
use collective::cartography::wire::{BlobResult, MAX_BLOB_BYTES, SkipReason};

use crate::parts::{Skip, index_part, parallel};
use crate::precheck::outline;

/// Indexes one blob. Every failure skips the whole file (fail closed): no
/// partial or garbage symbol list ever leaves the helper.
pub fn index_blob(bytes: &[u8]) -> BlobResult {
    let result = classify(bytes);
    // `proc-macro2` keeps every parsed file's text for span lookups until
    // the thread forgets it; the helper parses many blobs per run.
    proc_macro2::extra::invalidate_current_thread_spans();
    match result {
        Ok((symbols, refs)) => BlobResult::Ok { symbols, refs },
        Err(Skip { reason, at }) => BlobResult::Skipped { reason, at },
    }
}

/// Indexes one blob without splitting it across worker threads. Used by
/// cross-file pool workers so they never re-enter the pool and deadlock, and
/// by tests as the whole-file reference.
pub fn index_whole(bytes: &[u8]) -> BlobResult {
    let result = classify_with(bytes, false);
    proc_macro2::extra::invalidate_current_thread_spans();
    match result {
        Ok((symbols, refs)) => BlobResult::Ok { symbols, refs },
        Err(Skip { reason, at }) => BlobResult::Skipped { reason, at },
    }
}

fn classify(bytes: &[u8]) -> Result<(Vec<SymbolRecord>, FileRefs), Skip> {
    classify_with(bytes, true)
}

fn classify_with(bytes: &[u8], may_cut: bool) -> Result<(Vec<SymbolRecord>, FileRefs), Skip> {
    if bytes.len() > usize::try_from(MAX_BLOB_BYTES).unwrap_or(usize::MAX) {
        return Err(SkipReason::TooLarge.into());
    }
    let source = std::str::from_utf8(bytes).map_err(|_| SkipReason::NotUtf8)?;
    let outline = outline(bytes).ok_or(SkipReason::TooDeep)?;
    let cut = if may_cut {
        parallel(source, &outline)
    } else {
        None
    };
    let whole = match cut {
        Some(whole) => whole,
        None => index_part(source)?,
    };
    validate_records(&whole.symbols).map_err(|_| SkipReason::InvalidSymbols)?;
    let refs = FileRefs {
        refs: whole.refs,
        imports: whole.imports,
        written: whole.written,
    };
    validate_refs(&refs, whole.symbols.len()).map_err(|_| SkipReason::InvalidSymbols)?;
    Ok((whole.symbols, refs))
}
