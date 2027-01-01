//! What the AI reads: the changed lines of each symbol with a little around
//! them, and the lines that call it. Tests, documents, lock files and code that
//! only moved are left out.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use collective::cartography::arch_diff::{ArchDiff, SymbolKey};
use collective::cartography::graph::{EdgeKind, GraphFile, NodeId, SymbolGraph};
use collective::cartography::symbol::{SymbolKind, SymbolRecord};

use super::lines::{Line, Side, lines_of};
use crate::walkthrough::access::new_access;
use crate::walkthrough::cohort::{Cohort, file_cohort, is_risk_path, symbol_cohort};
use crate::walkthrough::test_reach::TestReach;
use crate::walkthrough::{clip, node_of};
use crate::walkthrough::{file_node_id, symbol_node_id};

/// Unchanged lines shown before and after the changed ones.
const AROUND: usize = 3;
/// Most lines shown that call one changed symbol.
const MAX_CALLERS: usize = 3;
/// Longest line shown, in characters.
const MAX_LINE_CHARS: usize = 400;
/// What the versions that a package manager chose are written in.
const LOCK_EXTENSION: &str = ".lock";
const LOCK_FILES: [&str; 4] = [
    "go.sum",
    "npm-shrinkwrap.json",
    "package-lock.json",
    "pnpm-lock.yaml",
];
const QUALNAME_SEPARATOR: &str = "::";

/// Both texts of a changed file; a missing one is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileText {
    /// Its path from the repository root.
    pub path: String,
    /// Its text in the base.
    pub old: String,
    /// Its text in the head.
    pub new: String,
}

/// The change that is looked at.
#[derive(Clone, Copy)]
pub struct Change<'a> {
    /// The symbol graph of the base tree.
    pub base: &'a SymbolGraph,
    /// The symbol graph of the head tree.
    pub head: &'a SymbolGraph,
    /// The changed files.
    pub files: &'a [FileText],
    /// The head's text of the files that call the changed code, by path.
    pub callers: &'a BTreeMap<String, String>,
}

/// One part of a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    /// The box of the walkthrough it is about.
    pub node: String,
    /// Its file.
    pub path: String,
    /// Its lines in the head, from 1; none when it only removes.
    pub lines: Option<(u32, u32)>,
    /// What the AI reads.
    pub text: String,
}

impl Piece {
    /// Itself, or as many pieces as it takes for none to have more than
    /// `max_bytes`, each with its own lines. Only a line longer than that is
    /// a piece of its own.
    #[must_use]
    pub fn split(self, max_bytes: usize) -> Vec<Self> {
        if self.text.len() <= max_bytes {
            return vec![self];
        }
        let (title, rows) = self.text.split_once('\n').unwrap_or(("", &self.text));
        let mut texts: Vec<String> = Vec::new();
        for row in rows.lines() {
            match texts.last_mut() {
                Some(text) if text.len() + row.len() < max_bytes => {
                    text.push_str(row);
                    text.push('\n');
                }
                _ => texts.push(format!("{title}\n{row}\n")),
            }
        }
        let piece = |text: String| {
            let numbers = || text.lines().skip(1).filter_map(number_of);
            Self {
                node: self.node.clone(),
                path: self.path.clone(),
                lines: numbers().min().zip(numbers().max()),
                text,
            }
        };
        texts.into_iter().map(piece).collect()
    }
}

/// The row of a piece that shows `line`. A removed one has no number to answer
/// with.
fn row_of(line: &Line<'_>) -> String {
    let text = clip(line.text, MAX_LINE_CHARS);
    match line.side {
        Side::Same => format!("{:>4}  {text}", line.number),
        Side::Old => format!("     -{text}"),
        Side::New => format!("{:>4} +{text}", line.number),
    }
}

/// The number that [`row_of`] gave to `row`, if any.
fn number_of(row: &str) -> Option<u32> {
    row.trim_start().split_once(' ')?.0.parse().ok()
}

/// Whether `path` is a file that a package manager writes and nobody reads.
fn is_lock_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.ends_with(LOCK_EXTENSION) || LOCK_FILES.contains(&name)
}

/// The parts of `change` to read, the riskiest first.
#[must_use]
pub fn pieces_of(change: &Change<'_>) -> Vec<Piece> {
    let diff = change.base.arch_diff(change.head);
    let look = Look {
        change,
        reach: TestReach::new(change.head),
        came: diff.moved_symbols.keys().collect(),
        went: diff.moved_symbols.values().collect(),
        diff: &diff,
    };
    let files = change.files.iter();
    let read = files
        .filter(|file| file_cohort(&file.path) != Cohort::TestsDocs && !is_lock_file(&file.path));
    let mut found: Vec<(bool, Piece)> = read.flat_map(|file| look.at(file)).collect();
    found.sort_by_key(|(risk, _)| !risk);
    found.into_iter().map(|(_, piece)| piece).collect()
}

struct Look<'a> {
    change: &'a Change<'a>,
    diff: &'a ArchDiff,
    reach: TestReach<'a>,
    /// Symbols that only moved: where they are, and where they were.
    came: BTreeSet<&'a SymbolKey>,
    went: BTreeSet<&'a SymbolKey>,
}

/// A line of a test, or of code that only moved.
struct NotRead;

/// Changed lines next to each other, of one symbol.
struct Run {
    first: usize,
    last: usize,
    owner: Option<SymbolKey>,
}

impl Look<'_> {
    fn at(&self, file: &FileText) -> Vec<(bool, Piece)> {
        let lines = lines_of(&file.old, &file.new);
        let mut base_symbols = SymbolIndex::new(self.change.base.file(&file.path));
        let mut head_symbols = SymbolIndex::new(self.change.head.file(&file.path));
        let mut runs: Vec<Run> = Vec::new();
        let mut left_out = BTreeSet::new();
        for (at, line) in lines.iter().enumerate() {
            if line.side == Side::Same {
                continue;
            }
            let Ok(owner) = self.owner(&file.path, line, &mut base_symbols, &mut head_symbols)
            else {
                left_out.insert(at);
                continue;
            };
            match runs.last_mut() {
                Some(run)
                    if at - run.last <= 2 * AROUND
                        && (run.owner.is_none() || owner.is_none() || run.owner == owner) =>
                {
                    run.last = at;
                    run.owner = run.owner.take().or(owner);
                }
                _ => runs.push(Run {
                    first: at,
                    last: at,
                    owner,
                }),
            }
        }
        let mut told = BTreeSet::new();
        let ends: Vec<(usize, usize)> = runs.iter().map(|run| (run.first, run.last)).collect();
        let around = |at: usize| {
            let start = at.checked_sub(1).map_or(0, |before| ends[before].1 + 1);
            let end = ends.get(at + 1).map_or(lines.len(), |next| next.0);
            let (first, last) = ends[at];
            (
                start.max(first.saturating_sub(AROUND)),
                end.min(last + AROUND + 1),
            )
        };
        let pieces = runs.iter().enumerate().map(|(at, run)| {
            let (start, end) = around(at);
            let shown: Vec<&Line<'_>> = (start..end)
                .filter(|at| !left_out.contains(at))
                .map(|at| &lines[at])
                .collect();
            self.piece(file, run, &shown, &mut told)
        });
        pieces.collect()
    }

    /// The symbol that `line` of `path` is in, or `None` when it is in none.
    fn owner<'s>(
        &self,
        path: &str,
        line: &Line<'_>,
        base_symbols: &mut SymbolIndex<'s>,
        head_symbols: &mut SymbolIndex<'s>,
    ) -> Result<Option<SymbolKey>, NotRead> {
        let (symbols, moved) = match line.side {
            Side::Old => (base_symbols, &self.went),
            _ => (head_symbols, &self.came),
        };
        let Some(symbol) = symbols.at(line.number) else {
            return Ok(None);
        };
        if symbol_cohort(path, &symbol.qualname, symbol.kind) == Cohort::TestsDocs {
            return Err(NotRead);
        }
        let key = SymbolKey {
            path: path.to_owned(),
            qualname: symbol.qualname.clone(),
            kind: symbol.kind,
        };
        if moved.contains(&key) {
            return Err(NotRead);
        }
        Ok((!matches!(key.kind, SymbolKind::Mod | SymbolKind::Impl)).then_some(key))
    }

    fn piece(
        &self,
        file: &FileText,
        run: &Run,
        shown: &[&Line<'_>],
        told: &mut BTreeSet<SymbolKey>,
    ) -> (bool, Piece) {
        let mut text = match &run.owner {
            Some(key) => format!("## {} in {}\n", key.qualname, file.path),
            None => format!("## {}\n", file.path),
        };
        for line in shown {
            text.push_str(&row_of(line));
            text.push('\n');
        }
        let node = run
            .owner
            .as_ref()
            .and_then(|key| Some((key, node_of(self.change.head, key)?)));
        if let Some((key, node)) = node
            && !self.diff.added_symbols.contains(key)
            && told.insert(key.clone())
        {
            for caller in self.callers(key, node) {
                let _ = writeln!(text, "Called at {caller}");
            }
        }
        let now = shown.iter().filter(|line| line.side != Side::Old);
        let numbers = || now.clone().map(|line| line.number);
        let piece = Piece {
            node: run
                .owner
                .as_ref()
                .map_or_else(|| file_node_id(&file.path), symbol_node_id),
            path: file.path.clone(),
            lines: numbers().min().zip(numbers().max()),
            text,
        };
        let risk = is_risk_path(&file.path) || node.is_some_and(|(key, at)| self.risk(key, at));
        (risk, piece)
    }

    /// Whether a changed symbol is worth reading first: no test reaches it,
    /// or it newly reaches outside the program.
    fn risk(&self, key: &SymbolKey, node: NodeId) -> bool {
        let before = node_of(self.change.base, key);
        self.reach.note(key, node).is_some()
            || new_access(self.change.head, node, self.change.base, before).is_some()
    }

    /// The lines that call the symbol at `node`, outside tests.
    fn callers(&self, key: &SymbolKey, node: NodeId) -> Vec<String> {
        let name = key.qualname.rsplit(QUALNAME_SEPARATOR).next();
        let name = name.unwrap_or(&key.qualname);
        let calls = self.change.head.incoming(node);
        let from: BTreeSet<NodeId> = calls
            .filter(|edge| edge.kind == EdgeKind::Calls && edge.from != node)
            .map(|edge| edge.from)
            .collect();
        let line_of = |from: NodeId| {
            let (file, caller) = self.change.head.symbol(from)?;
            let cohort = symbol_cohort(&file.path, &caller.qualname, caller.kind);
            if cohort == Cohort::TestsDocs {
                return None;
            }
            let text = self.change.callers.get(&file.path)?;
            let numbered = (1..).zip(text.lines());
            let mut inside =
                numbered.filter(|(at, _)| (caller.lines.start..=caller.lines.end).contains(at));
            let (at, line) = inside.find(|(_, line)| line.contains(name))?;
            Some(format!("{}:{at}: {}", file.path, line.trim()))
        };
        from.into_iter()
            .filter_map(line_of)
            .take(MAX_CALLERS)
            .collect()
    }
}

/// Per-file symbol spans sorted for monotonic line-number sweeps.
struct SymbolIndex<'a> {
    spans: Vec<(usize, &'a SymbolRecord)>,
    active: Vec<(usize, &'a SymbolRecord)>,
    next: usize,
    last_line: u32,
}

impl<'a> SymbolIndex<'a> {
    fn new(file: Option<&'a GraphFile>) -> Self {
        let mut spans: Vec<(usize, &'a SymbolRecord)> = file
            .map(|file| file.symbols.iter().enumerate().collect())
            .unwrap_or_default();
        spans.sort_unstable_by_key(|&(index, symbol)| {
            (symbol.lines.start, Reverse(symbol.lines.end), index)
        });
        Self {
            spans,
            active: Vec::new(),
            next: 0,
            last_line: 0,
        }
    }

    /// The narrowest symbol covering `number`, preserving original declaration
    /// order on equal span widths.
    fn at(&mut self, number: u32) -> Option<&'a SymbolRecord> {
        if number < self.last_line {
            self.active.clear();
            self.next = 0;
        }
        self.last_line = number;

        while let Some(&(index, symbol)) = self.spans.get(self.next) {
            if symbol.lines.start > number {
                break;
            }
            if symbol.lines.end >= number {
                self.active.push((index, symbol));
            }
            self.next += 1;
        }
        self.active.retain(|(_, symbol)| symbol.lines.end >= number);
        self.active
            .iter()
            .min_by_key(|(index, symbol)| (symbol.lines.end - symbol.lines.start, *index))
            .map(|(_, symbol)| *symbol)
    }
}
