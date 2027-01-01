//! Synthetic large-graph benchmark comparing linear scans against indexed
//! `SymbolGraph` lookups and edge traversals (`find`, `called_from`,
//! `plan_mutation`, and `build_flow`).
//!
//! ```text
//! cargo bench -p ruvi-harnessd --bench symbol_graph
//! ```

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use collective::cartography::arch_diff::{ArchDiff, SymbolKey};
use collective::cartography::ast1::Ast1Hasher;
use collective::cartography::graph::{Edge, EdgeKind, FileInput, NodeId, SymbolGraph};
use collective::cartography::refs::{FileRefs, RefKind, SymbolRef};
use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use ruvi_harnessd::mutation::{is_function, plan_mutation};
use ruvi_harnessd::walkthrough::{ChangedFile, Status, WalkthroughInput, build_flow};

/// Number of crates in the synthetic workspace.
const CRATES: usize = 8;
/// Rust files per crate (400 files total).
const FILES_PER_CRATE: usize = 50;
/// Regular functions per file (plus 1 test function per file).
const FUNS_PER_FILE: usize = 10;
/// Files modified between base and head.
const CHANGED_FILES: usize = 8;
/// Iterations per timing measurement.
const FIND_ROUNDS: usize = 200;
const TRAVERSAL_ROUNDS: usize = 25;
const MICROS_PER_MILLI: f64 = 1000.0;

fn main() -> ExitCode {
    let base = build_synthetic_graph("v1");
    let head = build_synthetic_graph("v2");
    let diff = base.arch_diff(&head);
    let crate_dirs: BTreeSet<String> = (0..CRATES).map(|c| format!("crates/crate_{c}")).collect();
    let changed_files: Vec<ChangedFile> = (0..CHANGED_FILES)
        .map(|f| ChangedFile {
            path: format!("crates/crate_0/src/mod_{f:03}.rs"),
            status: Status::Changed,
            hidden: Vec::new(),
            build_code: false,
            script: false,
            same_text: None,
        })
        .collect();

    println!(
        "synthetic graph: {} files, {} symbols, {} edges",
        head.files().len(),
        head.nodes().count(),
        head.edges().len(),
    );

    bench_find(&head);
    bench_called_from(&head);
    bench_plan_mutation(&diff, &head, &crate_dirs);
    bench_build_flow(&base, &head, &changed_files);

    ExitCode::SUCCESS
}

fn bench_find(graph: &SymbolGraph) {
    let queries: Vec<(String, String)> = (0..CRATES)
        .flat_map(|c| {
            (0..FILES_PER_CRATE).step_by(5).map(move |f| {
                (
                    format!("crates/crate_{c}/src/mod_{f:03}.rs"),
                    format!("fn_{c}_{f}_5"),
                )
            })
        })
        .collect();

    for (path, name) in &queries {
        assert_eq!(graph.find(path, name), linear_find(graph, path, name));
    }

    let before = measure(FIND_ROUNDS, || {
        for (path, name) in &queries {
            std::hint::black_box(linear_find(graph, path, name));
        }
    });
    let after = measure(FIND_ROUNDS, || {
        for (path, name) in &queries {
            std::hint::black_box(graph.find(path, name));
        }
    });
    report("SymbolGraph::find (80 queries)", before, after);
}

fn bench_called_from(graph: &SymbolGraph) {
    let roots: Vec<NodeId> = (0..CHANGED_FILES)
        .map(|f| {
            let path = format!("crates/crate_0/src/mod_{f:03}.rs");
            let name = format!("tests::t_0_{f}");
            graph.find(&path, &name)[0]
        })
        .collect();

    assert_eq!(graph.called_from(&roots), linear_called_from(graph, &roots));

    let before = measure(TRAVERSAL_ROUNDS, || {
        std::hint::black_box(linear_called_from(graph, &roots));
    });
    let after = measure(TRAVERSAL_ROUNDS, || {
        std::hint::black_box(graph.called_from(&roots));
    });
    report("SymbolGraph::called_from (8 test roots)", before, after);
}

fn bench_plan_mutation(diff: &ArchDiff, head: &SymbolGraph, crate_dirs: &BTreeSet<String>) {
    let expected = linear_plan_mutation(diff, head);
    let actual: Vec<(SymbolKey, Vec<SymbolKey>)> = plan_mutation(diff, head, crate_dirs)
        .into_iter()
        .map(|target| {
            let tests = target.tests.into_iter().map(|t| t.key).collect();
            (target.key, tests)
        })
        .collect();
    assert_eq!(actual, expected);

    let before = measure(TRAVERSAL_ROUNDS, || {
        std::hint::black_box(linear_plan_mutation(diff, head));
    });
    let after = measure(TRAVERSAL_ROUNDS, || {
        std::hint::black_box(plan_mutation(diff, head, crate_dirs));
    });
    report("mutation::plan_mutation", before, after);
}

fn bench_build_flow(base: &SymbolGraph, head: &SymbolGraph, files: &[ChangedFile]) {
    let input = WalkthroughInput {
        base,
        head,
        files,
        held: &[],
    };
    let flow = build_flow(&input);
    assert!(flow["nodes"].as_array().is_some_and(|n| !n.is_empty()));

    let after = measure(TRAVERSAL_ROUNDS, || {
        std::hint::black_box(build_flow(&input));
    });
    println!("walkthrough::build_flow: {} median per call", millis(after));
}

fn build_synthetic_graph(changed_tag: &str) -> SymbolGraph {
    let mut files = Vec::with_capacity(CRATES * FILES_PER_CRATE);
    for c in 0..CRATES {
        for f in 0..FILES_PER_CRATE {
            let path = format!("crates/crate_{c}/src/mod_{f:03}.rs");
            let mut records = Vec::with_capacity(FUNS_PER_FILE + 1);
            let mut refs = Vec::new();
            for s in 0..FUNS_PER_FILE {
                let tag = if c == 0 && f < CHANGED_FILES && s < 2 {
                    changed_tag
                } else {
                    "same"
                };
                records.push(make_symbol(&format!("fn_{c}_{f}_{s}"), tag, s));
                let from = u32::try_from(s).expect("symbol index");
                if s > 0 {
                    refs.push(SymbolRef {
                        from,
                        kind: RefKind::Calls,
                        path: vec![format!("fn_{c}_{f}_{}", s - 1)],
                        on: None,
                    });
                }
                if s + 2 < FUNS_PER_FILE {
                    refs.push(SymbolRef {
                        from,
                        kind: RefKind::ReferencesType,
                        path: vec![format!("fn_{c}_{f}_{}", s + 2)],
                        on: None,
                    });
                }
            }
            records.push(make_symbol(
                &format!("tests::t_{c}_{f}"),
                "test",
                FUNS_PER_FILE,
            ));
            refs.push(SymbolRef {
                from: u32::try_from(FUNS_PER_FILE).expect("test index"),
                kind: RefKind::Calls,
                path: vec![format!("fn_{c}_{f}_{}", FUNS_PER_FILE - 1)],
                on: None,
            });
            refs.sort();
            files.push((
                FileSymbols::new(path, records).expect("symbols"),
                FileRefs {
                    refs,
                    imports: Vec::new(),
                    written: Vec::new(),
                },
            ));
        }
    }
    let inputs: Vec<FileInput<'_>> = files.iter().map(|(s, r)| (s, r)).collect();
    SymbolGraph::build(&inputs)
}

fn make_symbol(name: &str, body: &str, idx: usize) -> SymbolRecord {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(body).expect("hash ident");
    let start = u32::try_from(idx * 5 + 1).expect("line");
    SymbolRecord {
        qualname: name.to_owned(),
        kind: SymbolKind::Fn,
        hash: hasher.finish().expect("finish"),
        lines: LineSpan {
            start,
            end: start + 3,
        },
    }
}

fn linear_find(graph: &SymbolGraph, path: &str, qualname: &str) -> Vec<NodeId> {
    let Some(file) = graph.files().iter().position(|file| file.path == path) else {
        return Vec::new();
    };
    graph.files()[file]
        .symbols
        .iter()
        .enumerate()
        .filter(|(_, symbol)| symbol.qualname == qualname)
        .map(|(symbol, _)| NodeId {
            file: u32::try_from(file).expect("file index"),
            symbol: u32::try_from(symbol).expect("symbol index"),
        })
        .collect()
}

fn linear_called_from(graph: &SymbolGraph, roots: &[NodeId]) -> BTreeMap<NodeId, bool> {
    let mut outgoing: HashMap<NodeId, Vec<&Edge>> = HashMap::new();
    for edge in graph.edges().iter().filter(|e| e.kind == EdgeKind::Calls) {
        outgoing.entry(edge.from).or_default().push(edge);
    }
    let mut reached: BTreeMap<NodeId, bool> = roots.iter().map(|node| (*node, true)).collect();
    for certain in [true, false] {
        let mut queue: VecDeque<NodeId> = reached.keys().copied().collect();
        while let Some(node) = queue.pop_front() {
            for edge in outgoing.get(&node).into_iter().flatten() {
                if (certain && edge.ambiguous) || reached.contains_key(&edge.to) {
                    continue;
                }
                reached.insert(edge.to, certain);
                queue.push_back(edge.to);
            }
        }
    }
    reached
}

fn linear_plan_mutation(diff: &ArchDiff, head: &SymbolGraph) -> Vec<(SymbolKey, Vec<SymbolKey>)> {
    diff.added_symbols
        .iter()
        .chain(&diff.changed_symbols)
        .filter(|key| is_function(key) && !diff.moved_symbols.contains_key(*key))
        .filter_map(|key| {
            let node = linear_find(head, &key.path, &key.qualname)
                .into_iter()
                .find(|n| head.symbol(*n).is_some_and(|(_, s)| s.kind == key.kind))?;
            let tests = linear_tests_reaching(head, node);
            (!tests.is_empty()).then(|| (key.clone(), tests))
        })
        .collect()
}

fn linear_tests_reaching(graph: &SymbolGraph, node: NodeId) -> Vec<SymbolKey> {
    let mut seen = BTreeSet::from([node]);
    let mut queue = vec![node];
    while let Some(to) = queue.pop() {
        for edge in graph.edges() {
            if edge.to == to && edge.kind == EdgeKind::Calls && seen.insert(edge.from) {
                queue.push(edge.from);
            }
        }
    }
    seen.into_iter()
        .filter_map(|n| {
            let (file, symbol) = graph.symbol(n)?;
            symbol.qualname.starts_with("tests::").then(|| SymbolKey {
                path: file.path.clone(),
                qualname: symbol.qualname.clone(),
                kind: symbol.kind,
            })
        })
        .collect()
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
        "{name}: baseline {} -> indexed {} [{speedup:.1}x faster]",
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
