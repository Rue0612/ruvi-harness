//! Synthetic benchmark comparing quadratic LCS and linear symbol scans
//! against linear-space Myers diff (`lines_of`) and indexed per-file symbol
//! lookup (`pieces_of`).
//!
//! ```text
//! cargo bench -p ruvi-harnessd --bench search
//! ```

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use collective::cartography::arch_diff::SymbolKey;
use collective::cartography::ast1::Ast1Hasher;
use collective::cartography::graph::{FileInput, SymbolGraph};
use collective::cartography::refs::FileRefs;
use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use ruvi_harnessd::search::{Change, FileText, Side, lines_of, pieces_of};

const CRATES: usize = 8;
const FILES_PER_CRATE: usize = 50;
const FUNS_PER_FILE: usize = 10;
const CHANGED_FILES: usize = 8;
const LINES_ROUNDS: usize = 15;
const PIECES_ROUNDS: usize = 25;
const MAX_LCS_PAIRS: usize = 4_000_000;
const MICROS_PER_MILLI: f64 = 1000.0;

fn main() -> ExitCode {
    bench_lines_2000();
    bench_lines_5000();
    bench_pieces_400_files();
    ExitCode::SUCCESS
}

fn bench_lines_2000() {
    let (old, new) = sparse_file_pair(2_000);
    let expected = baseline_lcs_common(&old, &new);
    let actual = lines_of(&old, &new);
    let same = actual.iter().filter(|l| l.side == Side::Same).count();
    assert_eq!(same, 1_998);
    assert_eq!(expected.len() + 19, same);

    let before = measure(LINES_ROUNDS, || {
        std::hint::black_box(baseline_lcs_common(&old, &new));
    });
    let after = measure(LINES_ROUNDS, || {
        std::hint::black_box(lines_of(&old, &new));
    });
    report("lines_of (2,000-line sparse edit)", before, after);
}

fn bench_lines_5000() {
    let (old, new) = sparse_file_pair(5_000);
    let actual = lines_of(&old, &new);
    let same = actual.iter().filter(|l| l.side == Side::Same).count();
    assert_eq!(same, 4_998);

    let after = measure(LINES_ROUNDS, || {
        std::hint::black_box(lines_of(&old, &new));
    });
    println!(
        "lines_of (5,000-line sparse edit, no fallback): {} median per call",
        millis(after),
    );
}

fn bench_pieces_400_files() {
    let base = build_synthetic_graph("v1");
    let head = build_synthetic_graph("v2");
    let files: Vec<FileText> = (0..CHANGED_FILES)
        .map(|c| build_changed_file(c, "v1", "v2"))
        .collect();
    let callers = BTreeMap::new();
    let change = Change {
        base: &base,
        head: &head,
        files: &files,
        callers: &callers,
    };

    println!(
        "synthetic repo: {} files, {} symbols, {} changed files",
        head.files().len(),
        head.nodes().count(),
        files.len(),
    );

    let pieces = pieces_of(&change);
    assert_eq!(pieces.len(), CHANGED_FILES * 2);

    let changed_lines: Vec<(&str, Vec<(Side, u32)>)> = files
        .iter()
        .map(|file| {
            let nums = lines_of(&file.old, &file.new)
                .into_iter()
                .filter(|line| line.side != Side::Same)
                .map(|line| (line.side, line.number))
                .collect();
            (file.path.as_str(), nums)
        })
        .collect();

    let before_lookup = measure(PIECES_ROUNDS, || {
        let mut hits = 0_usize;
        for (path, nums) in &changed_lines {
            for &(side, number) in nums {
                let graph = if side == Side::Old { &base } else { &head };
                if linear_symbol_at(graph, path, number).is_some() {
                    hits += 1;
                }
            }
        }
        std::hint::black_box(hits);
    });
    let after_lookup = measure(PIECES_ROUNDS, || {
        let mut hits = 0_usize;
        for (path, nums) in &changed_lines {
            let mut base_spans = sorted_spans(&base, path);
            let mut head_spans = sorted_spans(&head, path);
            for &(side, number) in nums {
                let spans = if side == Side::Old {
                    &mut base_spans
                } else {
                    &mut head_spans
                };
                if spans.at(number).is_some() {
                    hits += 1;
                }
            }
        }
        std::hint::black_box(hits);
    });
    report(
        "symbol_at lookup (400 files, 4,000 symbols)",
        before_lookup,
        after_lookup,
    );

    let pieces_time = measure(PIECES_ROUNDS, || {
        std::hint::black_box(pieces_of(&change));
    });
    println!(
        "pieces_of (400 files, 4,000 symbols): {} median per call",
        millis(pieces_time),
    );
}

fn sparse_file_pair(total: usize) -> (String, String) {
    let mut old = String::with_capacity(total * 16);
    let mut new = String::with_capacity(total * 16);
    for i in 1..=total {
        let _ = writeln!(old, "let value_{i} = {i};");
        if i == 10 || i == total - 10 {
            let _ = writeln!(new, "let value_{i} = {};", i + 1);
        } else {
            let _ = writeln!(new, "let value_{i} = {i};");
        }
    }
    (old, new)
}

fn baseline_lcs_common(old_text: &str, new_text: &str) -> Vec<(usize, usize)> {
    let old_all: Vec<&str> = old_text.lines().collect();
    let new_all: Vec<&str> = new_text.lines().collect();
    let before = old_all
        .iter()
        .zip(&new_all)
        .take_while(|(a, b)| a == b)
        .count();
    let (old_rest, new_rest) = (&old_all[before..], &new_all[before..]);
    let after = old_rest
        .iter()
        .rev()
        .zip(new_rest.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let old = &old_rest[..old_rest.len() - after];
    let new = &new_rest[..new_rest.len() - after];
    if old.len().saturating_mul(new.len()) > MAX_LCS_PAIRS {
        return Vec::new();
    }
    let width = new.len() + 1;
    let mut longest = vec![0_u32; (old.len() + 1) * width];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            longest[i * width + j] = if old[i] == new[j] {
                longest[(i + 1) * width + j + 1] + 1
            } else {
                longest[(i + 1) * width + j].max(longest[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j, mut found) = (0, 0, Vec::new());
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            found.push((i, j));
            (i, j) = (i + 1, j + 1);
        } else if longest[(i + 1) * width + j] >= longest[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    found
}

fn linear_symbol_at(graph: &SymbolGraph, path: &str, number: u32) -> Option<SymbolKey> {
    let file = graph.files().iter().find(|file| file.path == path)?;
    let symbol = file
        .symbols
        .iter()
        .filter(|symbol| (symbol.lines.start..=symbol.lines.end).contains(&number))
        .min_by_key(|symbol| symbol.lines.end - symbol.lines.start)?;
    Some(SymbolKey {
        path: path.to_owned(),
        qualname: symbol.qualname.clone(),
        kind: symbol.kind,
    })
}

struct BenchSpans<'a> {
    spans: Vec<(usize, &'a SymbolRecord)>,
    active: Vec<(usize, &'a SymbolRecord)>,
    next: usize,
}

impl<'a> BenchSpans<'a> {
    fn at(&mut self, number: u32) -> Option<&'a SymbolRecord> {
        while let Some(&(idx, sym)) = self.spans.get(self.next) {
            if sym.lines.start > number {
                break;
            }
            if sym.lines.end >= number {
                self.active.push((idx, sym));
            }
            self.next += 1;
        }
        self.active.retain(|(_, sym)| sym.lines.end >= number);
        self.active
            .iter()
            .min_by_key(|(idx, sym)| (sym.lines.end - sym.lines.start, *idx))
            .map(|(_, sym)| *sym)
    }
}

fn sorted_spans<'a>(graph: &'a SymbolGraph, path: &str) -> BenchSpans<'a> {
    let mut spans: Vec<(usize, &'a SymbolRecord)> = graph
        .file(path)
        .map(|file| file.symbols.iter().enumerate().collect())
        .unwrap_or_default();
    spans.sort_unstable_by_key(|&(idx, sym)| (sym.lines.start, Reverse(sym.lines.end), idx));
    BenchSpans {
        spans,
        active: Vec::new(),
        next: 0,
    }
}

fn build_synthetic_graph(tag: &str) -> SymbolGraph {
    let mut files = Vec::with_capacity(CRATES * FILES_PER_CRATE);
    for c in 0..CRATES {
        for f in 0..FILES_PER_CRATE {
            let path = format!("crates/crate_{c}/src/mod_{f:03}.rs");
            let mut records = Vec::with_capacity(FUNS_PER_FILE);
            for s in 0..FUNS_PER_FILE {
                let body = if f == FILES_PER_CRATE - 1 && s < 2 {
                    tag
                } else {
                    "same"
                };
                records.push(make_symbol(&format!("fn_{c}_{f}_{s}"), body, s));
            }
            files.push((
                FileSymbols::new(path, records).expect("symbols"),
                FileRefs::default(),
            ));
        }
    }
    let inputs: Vec<FileInput<'_>> = files.iter().map(|(s, r)| (s, r)).collect();
    SymbolGraph::build(&inputs)
}

fn make_symbol(name: &str, body: &str, idx: usize) -> SymbolRecord {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(body).expect("hash ident");
    let start = u32::try_from(idx * 20 + 1).expect("line");
    SymbolRecord {
        qualname: name.to_owned(),
        kind: SymbolKind::Fn,
        hash: hasher.finish().expect("finish"),
        lines: LineSpan {
            start,
            end: start + 18,
        },
    }
}

fn build_changed_file(c: usize, old_tag: &str, new_tag: &str) -> FileText {
    let f = FILES_PER_CRATE - 1;
    let path = format!("crates/crate_{c}/src/mod_{f:03}.rs");
    let render = |tag: &str| {
        let mut out = String::new();
        for s in 0..FUNS_PER_FILE {
            let _ = writeln!(out, "fn fn_{c}_{f}_{s}() {{");
            for line in 0..17 {
                if s < 2 && line % 2 == 0 {
                    let _ = writeln!(out, "    let x_{line} = \"{tag}\";");
                } else {
                    let _ = writeln!(out, "    let x_{line} = {line};");
                }
            }
            out.push_str("}\n\n");
        }
        out
    };
    FileText {
        path,
        old: render(old_tag),
        new: render(new_tag),
    }
}

fn measure(rounds: usize, mut f: impl FnMut()) -> Duration {
    let mut samples: Vec<Duration> = (0..rounds)
        .map(|_| {
            let start = Instant::now();
            f();
            start.elapsed()
        })
        .collect();
    samples.sort_unstable();
    samples[samples.len() / 2]
}

fn report(name: &str, before: Duration, after: Duration) {
    let speedup = ratio_duration(before, after);
    println!(
        "{name}: baseline {} -> optimized {} [{speedup:.1}x faster]",
        millis(before),
        millis(after),
    );
}

#[expect(clippy::cast_precision_loss, reason = "durations far below 2^52 us")]
fn millis(duration: Duration) -> String {
    format!("{:.3} ms", duration.as_micros() as f64 / MICROS_PER_MILLI)
}

#[expect(clippy::cast_precision_loss, reason = "durations far below 2^52 ns")]
fn ratio_duration(numerator: Duration, denominator: Duration) -> f64 {
    numerator.as_nanos() as f64 / denominator.as_nanos().max(1) as f64
}
