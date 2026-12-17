//! One blob in, one [`BlobResult`] out: the pure core the stdin loop wraps.

use collective::cartography::symbol::validate_records;
use collective::cartography::wire::{BlobResult, MAX_BLOB_BYTES, SkipReason};

use crate::extract::file_symbols;
use crate::normalize::normalize;
use crate::precheck::within_depth;

/// Indexes one blob. Every failure skips the whole file (fail closed): no
/// partial or garbage symbol list ever leaves the helper.
pub fn index_blob(bytes: &[u8]) -> BlobResult {
    let result = classify(bytes);
    // `proc-macro2` keeps every parsed file's text for span lookups until
    // the thread forgets it; the helper parses many blobs per run.
    proc_macro2::extra::invalidate_current_thread_spans();
    match result {
        Ok(symbols) => BlobResult::Ok { symbols },
        Err(reason) => BlobResult::Skipped { reason },
    }
}

fn classify(
    bytes: &[u8],
) -> Result<Vec<collective::cartography::symbol::SymbolRecord>, SkipReason> {
    if bytes.len() > usize::try_from(MAX_BLOB_BYTES).unwrap_or(usize::MAX) {
        return Err(SkipReason::TooLarge);
    }
    let source = std::str::from_utf8(bytes).map_err(|_| SkipReason::NotUtf8)?;
    if !within_depth(bytes) {
        return Err(SkipReason::TooDeep);
    }
    let mut file = syn::parse_file(source).map_err(|_| SkipReason::ParseError)?;
    normalize(&mut file);
    let symbols = file_symbols(&file).map_err(|_| SkipReason::InvalidSymbols)?;
    validate_records(&symbols).map_err(|_| SkipReason::InvalidSymbols)?;
    Ok(symbols)
}
