use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use collective::cartography::arch_diff::SymbolKey;
use collective::cartography::ast1::Ast1Hasher;
use collective::cartography::graph::SymbolGraph;
use collective::cartography::refs::{FileRefs, RefKind, SymbolRef};
use collective::cartography::stubs::{FnStubs, Stub};
use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};

use super::run::{MutationTree, Outcome, Phase, Source, run_mutation};
use super::{Target, answer, plan_mutation};
use crate::agent_zone_c::ConsoleRun;
use crate::proofs::run::CrateInfo;
use crate::proofs::{PlannedTest, TestTarget};

const TEXT: &str = "fn flag() -> bool { check() }";

fn key(path: &str, qualname: &str) -> SymbolKey {
    SymbolKey {
        path: path.to_owned(),
        qualname: qualname.to_owned(),
        kind: SymbolKind::Fn,
    }
}

fn target() -> Target {
    Target {
        key: key("src/lib.rs", "flag"),
        tests: vec![PlannedTest {
            key: key("src/lib.rs", "tests::flags"),
            crate_dir: String::new(),
            target: TestTarget::Unit,
            test_path: "tests::flags".to_owned(),
        }],
    }
}

fn sources() -> BTreeMap<String, Source> {
    let start = u32::try_from(TEXT.find('{').unwrap_or_default()).unwrap_or_default();
    let function = FnStubs {
        qualname: "flag".to_owned(),
        kind: SymbolKind::Fn,
        start,
        end: u32::try_from(TEXT.len()).unwrap_or_default(),
        stubs: vec![Stub::True, Stub::False],
    };
    let source = Source {
        text: TEXT.to_owned(),
        functions: vec![function],
    };
    BTreeMap::from([("src/lib.rs".to_owned(), source)])
}

fn crates() -> BTreeMap<String, CrateInfo> {
    let info = CrateInfo {
        package: Some("demo".to_owned()),
        has_lib: true,
        has_bins: false,
    };
    BTreeMap::from([(String::new(), info)])
}

/// Answers from the broken text in place: `build` and `test` exit codes.
struct FakeTree {
    broken: RefCell<String>,
    exits: fn(&str, bool) -> Option<i32>,
}

impl FakeTree {
    fn new(exits: fn(&str, bool) -> Option<i32>) -> Self {
        Self {
            broken: RefCell::new(String::new()),
            exits,
        }
    }
}

impl MutationTree for FakeTree {
    fn prepare(&self, broken: Option<(&str, &str)>) -> Result<(), String> {
        *self.broken.borrow_mut() = broken.map_or_else(String::new, |(_, text)| text.to_owned());
        Ok(())
    }

    fn cargo(&self, _phase: Phase, args: &[String]) -> Result<ConsoleRun, String> {
        let build = args.iter().any(|a| a == "--no-run");
        let exit_code = (self.exits)(&self.broken.borrow(), build);
        Ok(ConsoleRun {
            exit_code,
            timed_out: exit_code.is_none(),
            stdout: "test tests::flags ... ok\n".to_owned(),
            ..ConsoleRun::default()
        })
    }
}

fn outcome(exits: fn(&str, bool) -> Option<i32>) -> Vec<(usize, Outcome)> {
    let tree = FakeTree::new(exits);
    run_mutation(&[target()], &sources(), &crates(), &tree, 5).results
}

#[test]
fn a_body_every_test_passes_with_is_one_no_test_notices() {
    // Failing only for `true` still leaves `false` unnoticed.
    let results = outcome(|text, build| Some(i32::from(!build && text.contains("\ntrue\n"))));

    assert_eq!(results, [(0, Outcome::Survived(Stub::False))]);
}

#[test]
fn a_failing_test_for_each_body_protects_the_function() {
    let results = outcome(|text, build| Some(i32::from(!build && !text.is_empty())));

    assert_eq!(results, [(0, Outcome::Caught)]);
}

#[test]
fn bodies_that_do_not_build_are_not_counted() {
    let results = outcome(|text, _| Some(i32::from(!text.is_empty())));

    assert_eq!(results, [(0, Outcome::NotBuilt)]);
}

#[test]
fn a_run_past_its_time_limit_is_unfinished() {
    let results = outcome(|text, build| (build || text.is_empty()).then_some(0));

    assert_eq!(results, [(0, Outcome::Unfinished)]);
}

#[test]
fn the_limit_leaves_functions_out_and_the_summary_says_so() {
    let targets = [target(), target()];
    let tree = FakeTree::new(|_, _| Some(0));

    let report = run_mutation(&targets, &sources(), &crates(), &tree, 1);
    let answer = answer(report, &targets, 1);

    assert_eq!(answer.results.len(), 1);
    assert!(answer.results[0].risk);
    assert_eq!(
        answer.summary,
        "Broke 1 changed functions: 0 caught by a test, 1 that no test notices. \
         No test notices flag. 1 left out by the limit of 1 (max_mutated_functions)."
    );
}

#[test]
fn only_changed_functions_that_a_test_reaches_are_broken() {
    let base = graph(&[("old", &[])]);
    let head = graph(&[
        ("run", &[]),
        ("tests::runs", &["run"]),
        ("lonely", &[]),
        ("main", &["run"]),
    ]);

    let targets = plan_mutation(
        &base.symbol_diff(&head),
        &head,
        &BTreeSet::from([String::new()]),
    );

    let planned: Vec<(&str, &str)> = targets
        .iter()
        .map(|t| (t.key.qualname.as_str(), t.tests[0].test_path.as_str()))
        .collect();
    assert_eq!(planned, [("run", "tests::runs")]);
}

#[test]
fn tests_reaching_follows_transitive_calls_cycles_and_ignores_non_calls() {
    use collective::cartography::graph::EdgeKind;

    let base_symbols = FileSymbols::new(
        "src/lib.rs".to_owned(),
        vec![
            symbol("leaf", SymbolKind::Fn, "old"),
            symbol("mid_a", SymbolKind::Fn, "mid_a"),
            symbol("mid_b", SymbolKind::Fn, "mid_b"),
            symbol("tests::calls_chain", SymbolKind::Fn, "t1"),
            symbol("tests::type_only", SymbolKind::Fn, "t2"),
        ],
    )
    .unwrap();
    let base = SymbolGraph::build(&[(&base_symbols, &FileRefs::default())]);

    let head_symbols = FileSymbols::new(
        "src/lib.rs".to_owned(),
        vec![
            symbol("leaf", SymbolKind::Fn, "new"),
            symbol("mid_a", SymbolKind::Fn, "mid_a"),
            symbol("mid_b", SymbolKind::Fn, "mid_b"),
            symbol("tests::calls_chain", SymbolKind::Fn, "t1"),
            symbol("tests::type_only", SymbolKind::Fn, "t2"),
        ],
    )
    .unwrap();
    let mut head_refs = vec![
        SymbolRef {
            from: 1,
            kind: RefKind::Calls,
            path: vec!["leaf".to_owned()],
            on: None,
        },
        SymbolRef {
            from: 1,
            kind: RefKind::Calls,
            path: vec!["mid_b".to_owned()],
            on: None,
        },
        SymbolRef {
            from: 2,
            kind: RefKind::Calls,
            path: vec!["mid_a".to_owned()],
            on: None,
        },
        SymbolRef {
            from: 3,
            kind: RefKind::Calls,
            path: vec!["mid_b".to_owned()],
            on: None,
        },
        SymbolRef {
            from: 4,
            kind: RefKind::ReferencesType,
            path: vec!["leaf".to_owned()],
            on: None,
        },
    ];
    head_refs.sort();
    let head = SymbolGraph::build(&[(
        &head_symbols,
        &FileRefs {
            refs: head_refs,
            imports: Vec::new(),
            written: Vec::new(),
        },
    )]);

    let crate_dirs = BTreeSet::from([String::new()]);
    let targets = plan_mutation(&base.symbol_diff(&head), &head, &crate_dirs);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].key.qualname, "leaf");
    let test_paths: Vec<&str> = targets[0]
        .tests
        .iter()
        .map(|t| t.test_path.as_str())
        .collect();
    assert_eq!(test_paths, ["tests::calls_chain"]);

    // Verify exact parity with a linear `graph.edges()` reverse BFS.
    let leaf = head.find("src/lib.rs", "leaf")[0];
    let mut linear_seen = BTreeSet::from([leaf]);
    let mut queue = vec![leaf];
    while let Some(to) = queue.pop() {
        for edge in head.edges() {
            if edge.to == to && edge.kind == EdgeKind::Calls && linear_seen.insert(edge.from) {
                queue.push(edge.from);
            }
        }
    }
    let linear_tests: Vec<&str> = linear_seen
        .into_iter()
        .filter_map(|n| head.symbol(n).map(|(_, s)| s.qualname.as_str()))
        .filter(|name| name.starts_with("tests::"))
        .collect();
    assert_eq!(test_paths, linear_tests);
}

#[test]
fn plan_mutation_scales_on_large_synthetic_graph() {
    const FILES: usize = 220;
    const FUNS_PER_FILE: usize = 10;
    let make_tree = |changed_tag: &str| {
        let mut files = Vec::with_capacity(FILES);
        for f in 0..FILES {
            let path = format!("src/m_{f:03}.rs");
            let mut records = Vec::with_capacity(FUNS_PER_FILE + 1);
            let mut refs = Vec::new();
            for s in 0..FUNS_PER_FILE {
                let tag = if f < 5 && s == 0 { changed_tag } else { "same" };
                records.push(symbol(&format!("f_{f}_{s}"), SymbolKind::Fn, tag));
                if s > 0 {
                    refs.push(SymbolRef {
                        from: u32::try_from(s).unwrap(),
                        kind: RefKind::Calls,
                        path: vec![format!("f_{f}_{}", s - 1)],
                        on: None,
                    });
                }
            }
            records.push(symbol(&format!("tests::t_{f}"), SymbolKind::Fn, "test"));
            refs.push(SymbolRef {
                from: u32::try_from(FUNS_PER_FILE).unwrap(),
                kind: RefKind::Calls,
                path: vec![format!("f_{f}_{}", FUNS_PER_FILE - 1)],
                on: None,
            });
            refs.sort();
            files.push((
                FileSymbols::new(path, records).unwrap(),
                FileRefs {
                    refs,
                    imports: Vec::new(),
                    written: Vec::new(),
                },
            ));
        }
        let inputs: Vec<_> = files.iter().map(|(s, r)| (s, r)).collect();
        SymbolGraph::build(&inputs)
    };

    let base = make_tree("v1");
    let head = make_tree("v2");
    assert!(head.edges().len() >= 2000);
    let targets = plan_mutation(
        &base.symbol_diff(&head),
        &head,
        &BTreeSet::from([String::new()]),
    );
    assert_eq!(targets.len(), 5);
    for (i, target) in targets.iter().enumerate() {
        assert_eq!(target.key.qualname, format!("f_{i}_0"));
        assert_eq!(target.tests.len(), 1);
        assert_eq!(target.tests[0].test_path, format!("m_{i:03}::tests::t_{i}"));
    }
}

fn symbol(name: &str, kind: SymbolKind, body: &str) -> SymbolRecord {
    let mut hasher = Ast1Hasher::new();
    hasher.ident(body).unwrap();
    SymbolRecord {
        qualname: name.to_owned(),
        kind,
        hash: hasher.finish().unwrap(),
        lines: LineSpan { start: 1, end: 1 },
    }
}

/// A one-file graph of free functions: each name and what it calls.
fn graph(functions: &[(&str, &[&str])]) -> SymbolGraph {
    let records = functions
        .iter()
        .map(|(name, _)| {
            let mut hasher = Ast1Hasher::new();
            hasher.ident(name).unwrap();
            SymbolRecord {
                qualname: (*name).to_owned(),
                kind: SymbolKind::Fn,
                hash: hasher.finish().unwrap(),
                lines: LineSpan { start: 1, end: 1 },
            }
        })
        .collect();
    let mut refs: Vec<SymbolRef> = functions
        .iter()
        .enumerate()
        .flat_map(|(from, (_, calls))| {
            calls.iter().map(move |name| SymbolRef {
                from: u32::try_from(from).unwrap(),
                kind: RefKind::Calls,
                path: vec![(*name).to_owned()],
                on: None,
            })
        })
        .collect();
    refs.sort();
    let symbols = FileSymbols::new("src/lib.rs".to_owned(), records).unwrap();
    let refs = FileRefs {
        refs,
        imports: Vec::new(),
        written: Vec::new(),
    };
    SymbolGraph::build(&[(&symbols, &refs)])
}
