use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use collective::cartography::arch_diff::{SymbolDiff, SymbolKey};
use collective::cartography::symbol::SymbolKind;

use super::run::{CrateInfo, ProofConsole, Side, package_name, run_proofs};
use super::{GATES, GateResult, Proof, Unprovable, plan_proofs};
use crate::agent_zone_c::ConsoleRun;

/// A console that answers from canned output per side and records every
/// command it was asked to run.
struct FakeConsole {
    red: ConsoleRun,
    head: ConsoleRun,
    calls: RefCell<Vec<(Side, Vec<String>)>>,
}

impl ProofConsole for FakeConsole {
    fn cargo(&self, side: Side, args: &[String]) -> Result<ConsoleRun, String> {
        self.calls.borrow_mut().push((side, args.to_vec()));
        Ok(match side {
            Side::Red | Side::Before => self.red.clone(),
            Side::Head => self.head.clone(),
        })
    }
}

fn run(stdout: &str, exit: i32) -> ConsoleRun {
    ConsoleRun {
        exit_code: Some(exit),
        stdout: stdout.to_owned(),
        ..ConsoleRun::default()
    }
}

fn key(path: &str, qualname: &str) -> SymbolKey {
    SymbolKey {
        path: path.to_owned(),
        qualname: qualname.to_owned(),
        kind: SymbolKind::Fn,
    }
}

fn lib_crate() -> BTreeMap<String, CrateInfo> {
    BTreeMap::from([(
        String::new(),
        CrateInfo {
            package: Some("store".to_owned()),
            has_lib: true,
            has_bins: false,
        },
    )])
}

fn plan_for(keys: &[SymbolKey]) -> super::ProofPlan {
    let diff = SymbolDiff {
        added_symbols: keys.iter().cloned().collect(),
        ..SymbolDiff::default()
    };
    plan_proofs(&diff, &BTreeSet::from([String::new()]), &BTreeSet::new())
}

/// One run per side for all tests of a target, each test read from its own
/// libtest line: the red failure and head pass make a proof, the helper
/// that libtest never ran is dropped.
#[test]
fn tests_of_a_target_run_once_per_side() {
    let plan = plan_for(&[
        key("src/store_tests.rs", "saves"),
        key("src/store_tests.rs", "fixture"),
    ]);
    let console = FakeConsole {
        red: run("test store_tests::saves ... FAILED\n", 101),
        head: run("test store_tests::saves ... ok\n", 0),
        calls: RefCell::default(),
    };
    let report = run_proofs(&plan, &lib_crate(), &console, false);
    assert_eq!(report.proofs.len(), 1);
    assert_eq!(report.proofs[0].key.qualname, "saves");
    assert_eq!(report.proofs[0].proof, Proof::RedGreen);
    let calls = console.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, Side::Red);
    assert_eq!(calls[1].0, Side::Head);
    let args = &calls[0].1;
    assert_eq!(args[..5], ["test", "--offline", "-p", "store", "--lib"]);
    let tail: Vec<&str> = args[5..].iter().map(String::as_str).collect();
    assert_eq!(
        tail,
        [
            "--",
            "--exact",
            "store_tests::fixture",
            "store_tests::saves"
        ]
    );
}

/// Every command went through the `shell_cargo` policy, which adds
/// `--offline`: no proof run reaches the network or skips the agent's rules.
#[test]
fn every_command_passes_the_cargo_policy() {
    let plan = plan_for(&[key("src/store_tests.rs", "saves")]);
    let console = FakeConsole {
        red: run("", 101),
        head: run("test store_tests::saves ... ok\n", 0),
        calls: RefCell::default(),
    };
    let report = run_proofs(&plan, &lib_crate(), &console, true);
    assert_eq!(report.proofs[0].proof, Proof::RedGreenCompile);
    for (_, args) in console.calls.borrow().iter() {
        if args[0] != "fmt" {
            assert_eq!(args[1], "--offline", "{args:?}");
        }
    }
    assert_eq!(report.gates.len(), GATES.len());
    assert!(report.gates.iter().all(|(_, r)| *r == GateResult::Passed));
}

/// A crate whose manifest gave no plain package name cannot be named to
/// cargo, so its tests are reported, never run.
#[test]
fn a_crate_without_a_package_is_not_provable() {
    let plan = plan_for(&[key("src/store_tests.rs", "saves")]);
    let mut crates = lib_crate();
    crates.get_mut("").unwrap().package = None;
    let console = FakeConsole {
        red: run("", 0),
        head: run("", 0),
        calls: RefCell::default(),
    };
    let report = run_proofs(&plan, &crates, &console, false);
    assert_eq!(console.calls.borrow().len(), 0);
    assert_eq!(
        report.proofs[0].proof,
        Proof::NotProvable(Unprovable::NoCrate)
    );
}

/// A console that cannot start a run leaves the proof unfinished and the
/// reason in the report.
#[test]
fn a_run_that_cannot_start_is_unfinished() {
    struct Down;
    impl ProofConsole for Down {
        fn cargo(&self, _: Side, _: &[String]) -> Result<ConsoleRun, String> {
            Err("cargo could not start: no lease".to_owned())
        }
    }
    let plan = plan_for(&[key("src/store_tests.rs", "saves")]);
    let report = run_proofs(&plan, &lib_crate(), &Down, true);
    assert_eq!(report.proofs[0].proof, Proof::Unfinished);
    assert!(
        report
            .gates
            .iter()
            .all(|(_, r)| *r == GateResult::Unfinished)
    );
    assert_eq!(report.errors.len(), 2 + GATES.len());
}

/// A gate that fails is run again without the change, and only that one: the
/// report tells a failure the change brought from one that was there.
#[test]
fn a_failing_gate_is_run_without_the_change() {
    struct Mine {
        before: i32,
        calls: RefCell<Vec<Side>>,
    }
    impl ProofConsole for Mine {
        fn cargo(&self, side: Side, args: &[String]) -> Result<ConsoleRun, String> {
            self.calls.borrow_mut().push(side);
            Ok(match side {
                _ if args[0] == "fmt" => run("", 0),
                Side::Before => run("", self.before),
                _ => run("", 101),
            })
        }
    }
    for (before, expected) in [(0, GateResult::Failed), (1, GateResult::AlreadyFailing)] {
        let console = Mine {
            before,
            calls: RefCell::default(),
        };
        let report = run_proofs(&plan_for(&[]), &lib_crate(), &console, true);
        let results: Vec<GateResult> = report.gates.iter().map(|(_, r)| *r).collect();
        assert_eq!(results, [GateResult::Passed, expected, expected]);
        let calls = console.calls.borrow();
        assert_eq!(calls.iter().filter(|s| **s == Side::Before).count(), 2);
    }
}

/// Only plain cargo names are taken from a manifest, so the repository can
/// never put an option or other text on the command line.
#[test]
fn package_name_accepts_only_plain_names() {
    assert_eq!(
        package_name("[package]\nname = \"ruvi-harnessd\"\n"),
        Some("ruvi-harnessd".to_owned())
    );
    assert_eq!(package_name("[package]\nname = \"--config=x\"\n"), None);
    assert_eq!(package_name("[package]\nname = \"a b\"\n"), None);
    assert_eq!(package_name("[workspace]\nmembers = []\n"), None);
    assert_eq!(package_name("not toml ["), None);
}

/// Without its crates Cargo says nothing about the change: no test fails and
/// no gate failed, but none counts as passed.
#[test]
fn a_missing_crate_is_no_failure_of_the_change() {
    let missing = ConsoleRun {
        stderr: "error: failed to download `itoa v1.0.19`\n\nCaused by:\n  attempting to make \
                 an HTTP request, but --offline was specified\n"
            .to_owned(),
        ..run("", 101)
    };
    let console = FakeConsole {
        red: missing.clone(),
        head: missing,
        calls: RefCell::default(),
    };
    let plan = plan_for(&[key("src/store_tests.rs", "saves")]);
    let report = run_proofs(&plan, &lib_crate(), &console, true);
    let proof = Proof::NotProvable(Unprovable::MissingCrate);
    assert_eq!(report.proofs.len(), 1);
    assert_eq!(report.proofs[0].proof, proof);
    assert!(proof.is_risk());
    let missing = |(_, result): &(_, _)| *result == GateResult::MissingCrate;
    assert!(report.gates.iter().all(missing));
    let node = super::gate_node(&report.gates);
    assert_eq!(node["kind"], "risk");
    assert!(node["body"].as_str().unwrap().contains("cargo fetch"));
}
