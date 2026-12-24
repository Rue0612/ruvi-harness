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
        &base.arch_diff(&head),
        &head,
        &BTreeSet::from([String::new()]),
    );

    let planned: Vec<(&str, &str)> = targets
        .iter()
        .map(|t| (t.key.qualname.as_str(), t.tests[0].test_path.as_str()))
        .collect();
    assert_eq!(planned, [("run", "tests::runs")]);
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
            })
        })
        .collect();
    refs.sort();
    let symbols = FileSymbols::new("src/lib.rs".to_owned(), records).unwrap();
    let refs = FileRefs {
        refs,
        imports: Vec::new(),
    };
    SymbolGraph::build(&[(&symbols, &refs)])
}
