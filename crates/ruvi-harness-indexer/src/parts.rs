//! Indexing a large file in parts on several threads, and joining the
//! parts' results into the whole file's ([`crate::split`] cuts the file).

use std::sync::mpsc;

use collective::cartography::ast1::hash_encoded;
use collective::cartography::refs::{Import, SymbolRef};
use collective::cartography::symbol::SymbolRecord;
use collective::cartography::wire::{SkipReason, SourcePosition};

use collective::cartography::written::Written;

use crate::extract::{Braced, file_symbols};
use crate::hash::close;
use crate::normalize::normalize;
use crate::pool::{self, SpanResetGuard};
use crate::precheck::Outline;
use crate::refs::file_imports;
use crate::split::{PartPlan, plan, plan_lines};

/// What one piece of source (the whole file, or one part of it) holds.
#[derive(Default)]
pub struct Part {
    /// Every symbol, in source order.
    pub symbols: Vec<SymbolRecord>,
    /// What each symbol names.
    pub refs: Vec<SymbolRef>,
    /// The types written for them.
    pub written: Vec<Written>,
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
        written: extracted.written,
        braced: extracted.last_braced,
        top_items: file.items.len(),
    })
}

/// Indexes a large file in parts across the persistent worker pool and joins
/// them. `None` when the file stays whole, when called from a pool worker, or
/// when any part fails: the caller then indexes the whole file, which also
/// gives the right skip reason.
pub fn parallel(source: &str, outline: &Outline) -> Option<Part> {
    parallel_with(source, outline, pool::worker_count())
}

/// [`parallel`] for `threads` parts, whatever the machine offers.
pub fn parallel_with(source: &str, outline: &Outline, threads: usize) -> Option<Part> {
    if pool::is_worker_thread() {
        return None;
    }
    let plans = plan(source, outline, threads);
    if plans.len() < 2 {
        return None;
    }
    let lines = plan_lines(source, &plans);
    let pool = pool::global();
    let (tx, rx) = mpsc::channel();
    for (offset, (part_plan, &part_lines)) in plans[1..].iter().zip(&lines[1..]).enumerate() {
        let index = offset + 1;
        let text = part_plan.text_with_lines(source, part_lines).into_owned();
        let job_tx = tx.clone();
        pool.submit(move || {
            let _ = job_tx.send((index, index_part(&text).ok()));
        });
    }
    drop(tx);

    let first = {
        let _guard = SpanResetGuard;
        let text = plans[0].text_with_lines(source, lines[0]);
        index_part(&text).ok()
    };

    let mut results: Vec<Option<Part>> = (0..plans.len()).map(|_| None).collect();
    results[0] = first;
    for (index, part) in rx {
        results[index] = part;
    }

    let mut joiner = Joiner::default();
    for ((part_plan, part_lines), result) in plans.iter().zip(lines).zip(results) {
        joiner.add(part_plan, result?, part_lines.lines_before)?;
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
            part.written.retain(|written| written.of != 0);
            for written in &mut part.written {
                written.of -= 1;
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
        for written in &mut later.written {
            written.of = written.of.saturating_add(base);
        }
        self.whole.symbols.append(&mut later.symbols);
        self.whole.refs.append(&mut later.refs);
        self.whole.written.append(&mut later.written);
        self.whole.imports.append(&mut later.imports);
    }
}

/// A part's line as the file's.
fn shift(line: u32, lines_before: usize) -> u32 {
    line.saturating_add(u32::try_from(lines_before).unwrap_or(u32::MAX))
}
