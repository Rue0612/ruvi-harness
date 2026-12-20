//! Indexing a large file in parts on several threads, and joining the
//! parts' results into the whole file's ([`crate::split`] cuts the file).

use std::num::NonZero;
use std::sync::OnceLock;
use std::thread;

use collective::cartography::ast1::hash_encoded;
use collective::cartography::refs::{Import, SymbolRef};
use collective::cartography::symbol::SymbolRecord;
use collective::cartography::wire::{SkipReason, SourcePosition};

use crate::extract::{Braced, file_symbols};
use crate::hash::close;
use crate::normalize::normalize;
use crate::precheck::Outline;
use crate::refs::file_imports;
use crate::run::PARSE_STACK_BYTES;
use crate::split::{MAX_PART_THREADS, PartPlan, plan};

/// Name of a thread that indexes one part of a file.
const PART_THREAD_NAME: &str = "indexer-part";

/// What one piece of source (the whole file, or one part of it) holds.
#[derive(Default)]
pub struct Part {
    /// Every symbol, in source order.
    pub symbols: Vec<SymbolRecord>,
    /// What each symbol names.
    pub refs: Vec<SymbolRef>,
    /// The piece's `use` declarations.
    pub imports: Vec<Import>,
    /// The piece's last top-level braced item, for a members part.
    braced: Option<Braced>,
    /// How many top-level items the piece parsed to.
    top_items: usize,
}

/// Why a piece is skipped, with where the parser stopped when it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Skip {
    /// The reason sent to the daemon.
    pub reason: SkipReason,
    /// Where the parser stopped, for a parse error.
    pub at: Option<SourcePosition>,
}

impl From<SkipReason> for Skip {
    fn from(reason: SkipReason) -> Self {
        Self { reason, at: None }
    }
}

/// Where a parse error starts, counted from 1; `None` when the position
/// does not fit the wire format.
fn position(err: &syn::Error) -> Option<SourcePosition> {
    let start = err.span().start();
    Some(SourcePosition {
        line: u32::try_from(start.line).ok()?,
        column: u32::try_from(start.column).ok()?.checked_add(1)?,
    })
}

/// Parses and indexes one piece of source on the calling thread.
///
/// # Errors
///
/// The reason to skip the piece.
pub fn index_part(source: &str) -> Result<Part, Skip> {
    let mut file = syn::parse_file(source).map_err(|err| Skip {
        reason: SkipReason::ParseError,
        at: position(&err),
    })?;
    normalize(&mut file);
    let extracted = file_symbols(&mut file).map_err(|_| SkipReason::InvalidSymbols)?;
    Ok(Part {
        imports: file_imports(&file),
        symbols: extracted.records,
        refs: extracted.refs,
        braced: extracted.last_braced,
        top_items: file.items.len(),
    })
}

/// Indexes a large file in parts, one thread each, and joins them. `None`
/// when the file stays whole or any part fails: the caller then indexes
/// the whole file, which also gives the right skip reason.
pub fn parallel(source: &str, outline: &Outline) -> Option<Part> {
    parallel_with(source, outline, part_threads())
}

/// [`parallel`] for `threads` threads, whatever the machine offers.
pub fn parallel_with(source: &str, outline: &Outline, threads: usize) -> Option<Part> {
    let plans = plan(source, outline, threads);
    if plans.len() < 2 {
        return None;
    }
    let results: Vec<Option<(Part, usize)>> = thread::scope(|scope| {
        let workers: Vec<_> = plans
            .iter()
            .map(|part_plan| {
                thread::Builder::new()
                    .name(PART_THREAD_NAME.to_owned())
                    .stack_size(PARSE_STACK_BYTES)
                    .spawn_scoped(scope, move || {
                        let (text, lines_before) = part_plan.text(source);
                        index_part(&text).ok().map(|part| (part, lines_before))
                    })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.ok().and_then(|handle| handle.join().ok().flatten()))
            .collect()
    });
    let mut joiner = Joiner::default();
    for (part_plan, result) in plans.iter().zip(results) {
        let (part, lines_before) = result?;
        joiner.add(part_plan, part, lines_before)?;
    }
    Some(joiner.whole)
}

/// The parts joined so far.
#[derive(Default)]
struct Joiner {
    whole: Part,
    /// The braced item whose members are being joined: its index in
    /// `whole.symbols`, its header and its members' encodings so far.
    open: Option<(usize, Vec<u8>, Vec<u8>)>,
}

impl Joiner {
    /// Adds the next part, or `None` when it does not fit the plan.
    fn add(&mut self, part_plan: &PartPlan, mut part: Part, lines_before: usize) -> Option<()> {
        let &PartPlan::Members { first, last, .. } = part_plan else {
            self.append(part, lines_before);
            return Some(());
        };
        let braced = part.braced.take().filter(|_| part.top_items == 1)?;
        if first {
            let at = self.whole.symbols.len();
            self.open = Some((at, braced.header().to_vec(), braced.members().to_vec()));
            self.append(part, lines_before);
        } else {
            let (at, _, members) = self.open.as_mut()?;
            let at = *at;
            members.extend_from_slice(braced.members());
            let container = part.symbols.first()?.lines.end;
            let container_end = shift(container, lines_before);
            part.symbols.remove(0);
            part.refs.retain(|reference| reference.from != 0);
            for reference in &mut part.refs {
                reference.from -= 1;
            }
            self.append(part, lines_before);
            self.whole.symbols[at].lines.end = container_end;
        }
        if last {
            let (at, header, members) = self.open.take()?;
            self.whole.symbols[at].hash = hash_encoded(&close(header, &members));
        }
        Some(())
    }

    /// Appends a part, whose lines start after `lines_before` lines of the
    /// file and whose symbols follow the ones already joined.
    fn append(&mut self, mut later: Part, lines_before: usize) {
        for symbol in &mut later.symbols {
            symbol.lines.start = shift(symbol.lines.start, lines_before);
            symbol.lines.end = shift(symbol.lines.end, lines_before);
        }
        let base = u32::try_from(self.whole.symbols.len()).unwrap_or(u32::MAX);
        for reference in &mut later.refs {
            reference.from = reference.from.saturating_add(base);
        }
        self.whole.symbols.append(&mut later.symbols);
        self.whole.refs.append(&mut later.refs);
        self.whole.imports.append(&mut later.imports);
    }
}

/// A part's line as the file's.
fn shift(line: u32, lines_before: usize) -> u32 {
    line.saturating_add(u32::try_from(lines_before).unwrap_or(u32::MAX))
}

/// How many threads a large file is cut for: the threads the machine
/// offers, at most [`MAX_PART_THREADS`]. Asked once per process.
fn part_threads() -> usize {
    static THREADS: OnceLock<usize> = OnceLock::new();
    *THREADS.get_or_init(|| {
        thread::available_parallelism()
            .map_or(1, NonZero::get)
            .min(MAX_PART_THREADS)
    })
}
