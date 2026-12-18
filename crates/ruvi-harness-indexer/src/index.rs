//! One blob in, one [`BlobResult`] out: the pure core the stdin loop wraps.

use std::num::NonZero;
use std::ops::Range;
use std::sync::OnceLock;
use std::thread;

use collective::cartography::refs::{FileRefs, Import, SymbolRef, validate_refs};
use collective::cartography::symbol::{SymbolRecord, validate_records};
use collective::cartography::wire::{BlobResult, MAX_BLOB_BYTES, SkipReason};

use crate::extract::file_symbols;
use crate::normalize::normalize;
use crate::precheck::top_level_ends;
use crate::refs::file_imports;
use crate::run::PARSE_STACK_BYTES;
use crate::split::{MAX_PARTS, PARALLEL_MIN_BYTES, lines_before, plan};

/// Name of a thread that indexes one part of a file.
const PART_THREAD_NAME: &str = "indexer-part";

/// Indexes one blob. Every failure skips the whole file (fail closed): no
/// partial or garbage symbol list ever leaves the helper.
pub fn index_blob(bytes: &[u8]) -> BlobResult {
    let result = classify(bytes);
    // `proc-macro2` keeps every parsed file's text for span lookups until
    // the thread forgets it; the helper parses many blobs per run. Part
    // threads forget theirs when they end.
    proc_macro2::extra::invalidate_current_thread_spans();
    match result {
        Ok((symbols, refs)) => BlobResult::Ok { symbols, refs },
        Err(reason) => BlobResult::Skipped { reason },
    }
}

/// [`index_blob`] that never cuts the file: the reference the parts must
/// match.
#[cfg(test)]
pub fn index_whole(bytes: &[u8]) -> BlobResult {
    let result = classify_with(bytes, false);
    proc_macro2::extra::invalidate_current_thread_spans();
    match result {
        Ok((symbols, refs)) => BlobResult::Ok { symbols, refs },
        Err(reason) => BlobResult::Skipped { reason },
    }
}

fn classify(bytes: &[u8]) -> Result<(Vec<SymbolRecord>, FileRefs), SkipReason> {
    classify_with(bytes, true)
}

fn classify_with(
    bytes: &[u8],
    may_cut: bool,
) -> Result<(Vec<SymbolRecord>, FileRefs), SkipReason> {
    if bytes.len() > usize::try_from(MAX_BLOB_BYTES).unwrap_or(usize::MAX) {
        return Err(SkipReason::TooLarge);
    }
    let source = std::str::from_utf8(bytes).map_err(|_| SkipReason::NotUtf8)?;
    let ends = top_level_ends(bytes).ok_or(SkipReason::TooDeep)?;
    let cut = if may_cut { parallel(source, &ends) } else { None };
    let whole = match cut {
        Some(whole) => whole,
        None => index_part(source)?,
    };
    validate_records(&whole.symbols).map_err(|_| SkipReason::InvalidSymbols)?;
    let refs = FileRefs {
        refs: whole.refs,
        imports: whole.imports,
    };
    validate_refs(&refs, whole.symbols.len()).map_err(|_| SkipReason::InvalidSymbols)?;
    Ok((whole.symbols, refs))
}

/// What one piece of source (the whole file, or one part of it) holds.
#[derive(Default)]
struct Part {
    symbols: Vec<SymbolRecord>,
    refs: Vec<SymbolRef>,
    imports: Vec<Import>,
}

impl Part {
    /// Appends a later part, whose lines start after `lines_before` lines
    /// of the file and whose symbols follow the ones already here.
    fn append(&mut self, mut later: Self, lines_before: usize) {
        let shift = u32::try_from(lines_before).unwrap_or(u32::MAX);
        for symbol in &mut later.symbols {
            symbol.lines.start = symbol.lines.start.saturating_add(shift);
            symbol.lines.end = symbol.lines.end.saturating_add(shift);
        }
        let base = u32::try_from(self.symbols.len()).unwrap_or(u32::MAX);
        for reference in &mut later.refs {
            reference.from = reference.from.saturating_add(base);
        }
        self.symbols.append(&mut later.symbols);
        self.refs.append(&mut later.refs);
        self.imports.append(&mut later.imports);
    }
}

/// Indexes a large file in parts, one thread each, and joins them. `None`
/// when the file stays whole or any part fails: the caller then indexes
/// the whole file, which also gives the right skip reason.
fn parallel(source: &str, ends: &[usize]) -> Option<Part> {
    if source.len() < PARALLEL_MIN_BYTES {
        return None;
    }
    let parts = plan(source, ends, part_threads());
    if parts.len() < 2 {
        return None;
    }
    let results: Vec<Option<Part>> = thread::scope(|scope| {
        let workers: Vec<_> = parts
            .iter()
            .map(|range| {
                let text = &source[range.clone()];
                thread::Builder::new()
                    .name(PART_THREAD_NAME.to_owned())
                    .stack_size(PARSE_STACK_BYTES)
                    .spawn_scoped(scope, move || index_part(text).ok())
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.ok().and_then(|handle| handle.join().ok().flatten()))
            .collect()
    });
    join(source, &parts, results)
}

fn join(source: &str, parts: &[Range<usize>], results: Vec<Option<Part>>) -> Option<Part> {
    let mut whole = Part::default();
    for (range, part) in parts.iter().zip(results) {
        whole.append(part?, lines_before(source, range.start));
    }
    Some(whole)
}

/// Parses and indexes one piece of source on the calling thread.
fn index_part(source: &str) -> Result<Part, SkipReason> {
    let mut file = syn::parse_file(source).map_err(|_| SkipReason::ParseError)?;
    normalize(&mut file);
    let extracted = file_symbols(&mut file).map_err(|_| SkipReason::InvalidSymbols)?;
    Ok(Part {
        imports: file_imports(&file),
        symbols: extracted.records,
        refs: extracted.refs,
    })
}

/// How many parts a large file is cut into: the threads the machine
/// offers, at most [`MAX_PARTS`]. Asked once per process.
fn part_threads() -> usize {
    static THREADS: OnceLock<usize> = OnceLock::new();
    *THREADS.get_or_init(|| {
        thread::available_parallelism()
            .map_or(1, NonZero::get)
            .min(MAX_PARTS)
    })
}
