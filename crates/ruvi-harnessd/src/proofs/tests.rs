use std::collections::BTreeSet;

use collective::cartography::arch_diff::{SymbolDiff, SymbolKey};
use collective::cartography::symbol::{LineSpan, SymbolKind};
use ruvi_harness_sandbox::{CargoShimDecision, classify_cargo};

use super::*;

fn key(path: &str, qualname: &str, kind: SymbolKind) -> SymbolKey {
    SymbolKey {
        path: path.to_owned(),
        qualname: qualname.to_owned(),
        kind,
    }
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// A diff that adds `added` and changes `changed`.
fn diff(added: &[SymbolKey], changed: &[SymbolKey]) -> SymbolDiff {
    SymbolDiff {
        added_symbols: added.iter().cloned().collect(),
        changed_symbols: changed.iter().cloned().collect(),
        ..SymbolDiff::default()
    }
}

/// Every pairing of runs maps to the chosen badge: a failure before and
/// a pass after is the only full proof, a build failure before is the weaker
/// one, and a head without the test means it was a helper, not a test.
#[test]
fn classify_covers_every_pair() {
    use TestRun::{BuildFailed, Failed, NotFound, Passed, Unfinished};
    assert_eq!(classify(Failed, Passed), Some(Proof::RedGreen));
    assert_eq!(classify(BuildFailed, Passed), Some(Proof::RedGreenCompile));
    assert_eq!(classify(Passed, Passed), Some(Proof::NoProof));
    assert_eq!(
        classify(NotFound, Passed),
        Some(Proof::NotProvable(Unprovable::NotInOldCode))
    );
    assert_eq!(classify(Unfinished, Passed), Some(Proof::Unfinished));
    for red in [Passed, Failed, BuildFailed, NotFound, Unfinished] {
        assert_eq!(classify(red, Failed), Some(Proof::Failing));
        assert_eq!(classify(red, BuildFailed), Some(Proof::Failing));
        assert_eq!(classify(red, Unfinished), Some(Proof::Unfinished));
        assert_eq!(classify(red, NotFound), None);
    }
}

/// Everything but a proof is a risk, so Ruvi's count of the tests group's
/// nodes that are not a risk never counts an unproven test.
#[test]
fn every_unproven_test_is_a_risk() {
    assert!(Proof::NoProof.is_risk());
    assert!(Proof::Failing.is_risk());
    assert!(Proof::Unfinished.is_risk());
    assert!(Proof::NotProvable(Unprovable::InSourceFile).is_risk());
    assert!(!Proof::RedGreen.is_risk());
    assert!(!Proof::RedGreenCompile.is_risk());
}

/// libtest's own result line decides, and only for the exact path: a test
/// whose name merely contains the path, or agent output that mimics a line
/// mid-text, does not count.
#[test]
fn parse_reads_only_the_exact_result_line() {
    let out = "running 2 tests\n\
               test a::b_tests::adds_one_more ... FAILED\n\
               test a::b_tests::adds_one ... ok\n\
               note: test a::b_tests::adds_one ... FAILED\n";
    assert_eq!(
        parse_test_run(out, "a::b_tests::adds_one", Some(101)),
        TestRun::Passed
    );
    assert_eq!(
        parse_test_run(out, "a::b_tests::adds_one_more", Some(101)),
        TestRun::Failed
    );
}

/// Without a result line, the exit code says why: stopped, built but not
/// run (absent or ignored), or not built.
#[test]
fn parse_without_a_line_falls_back_to_the_exit_code() {
    let out = "test x ... ignored\n";
    assert_eq!(parse_test_run(out, "x", None), TestRun::Unfinished);
    assert_eq!(parse_test_run(out, "x", Some(0)), TestRun::NotFound);
    assert_eq!(parse_test_run("", "x", Some(101)), TestRun::BuildFailed);
}

/// Every gate is a command the `shell_cargo` policy allows, so a gate never
/// needs a path around the agent's own rules.
#[test]
fn gates_pass_the_cargo_shim_policy() {
    for gate in GATES {
        let decision = classify_cargo(gate.args);
        assert!(
            matches!(decision, CargoShimDecision::Run { .. }),
            "{}: {decision:?}",
            gate.name
        );
    }
}

/// A gate passes only on exit code 0; a stopped run is its own result.
#[test]
fn gate_result_follows_the_exit_code() {
    assert_eq!(GateResult::from_exit(Some(0)), GateResult::Passed);
    assert_eq!(GateResult::from_exit(Some(1)), GateResult::Failed);
    assert_eq!(GateResult::from_exit(None), GateResult::Unfinished);
}

/// Tests in `tests.rs` and sibling `_tests.rs` files and integration files are located by
/// crate, target and libtest path; the nearest crate directory wins.
#[test]
fn plan_locates_tests_by_crate_and_module() {
    let unit = key("crates/a/src/x/y_tests.rs", "adds", SymbolKind::Fn);
    let root = key("crates/a/src/lib_tests.rs", "boots", SymbolKind::Fn);
    let integ = key("crates/a/tests/api.rs", "serves", SymbolKind::Fn);
    let integ_dir = key("crates/a/tests/e2e/main.rs", "runs", SymbolKind::Fn);
    let module = key("crates/a/src/x/tests.rs", "parses", SymbolKind::Fn);
    let d = diff(&[unit.clone(), root, integ.clone(), module], &[integ_dir]);
    let crates = set(&["", "crates/a"]);
    let plan = plan_proofs(&d, &crates, &BTreeSet::new());
    let found: Vec<(&str, &TestTarget, &str)> = plan
        .tests
        .iter()
        .map(|t| (t.crate_dir.as_str(), &t.target, t.test_path.as_str()))
        .collect();
    assert!(found.contains(&("crates/a", &TestTarget::Unit, "x::y_tests::adds")));
    assert!(found.contains(&("crates/a", &TestTarget::Unit, "lib_tests::boots")));
    assert!(found.contains(&("crates/a", &TestTarget::Unit, "x::tests::parses")));
    let api = TestTarget::Integration("api".to_owned());
    assert!(found.contains(&("crates/a", &api, "serves")));
    let e2e = TestTarget::Integration("e2e".to_owned());
    assert!(found.contains(&("crates/a", &e2e, "runs")));
    assert!(plan.unprovable.is_empty(), "{:?}", plan.unprovable);
    assert_eq!(plan.tests.iter().filter(|t| t.key == unit).count(), 1);
    assert!(plan.tests.iter().any(|t| t.key == integ));
}

/// A test inside a source file cannot run against the old code without the
/// new code next to it, so it is reported as not provable (the chosen rule),
/// never run with the head code in place.
#[test]
fn plan_marks_inline_tests_not_provable() {
    let inline = key("src/store.rs", "tests::saves", SymbolKind::Fn);
    let plan = plan_proofs(
        &diff(std::slice::from_ref(&inline), &[]),
        &set(&[""]),
        &BTreeSet::new(),
    );
    assert_eq!(plan.tests, Vec::new());
    assert_eq!(plan.unprovable, vec![(inline, Unprovable::InSourceFile)]);
}

/// Only free `fn`s in test code are candidates: changed source code, types
/// in test files and methods are not tests.
#[test]
fn plan_ignores_what_is_not_a_test() {
    let d = diff(
        &[
            key("src/store.rs", "save", SymbolKind::Fn),
            key("src/store_tests.rs", "Fixture", SymbolKind::Struct),
            key("src/store_tests.rs", "Fixture::new", SymbolKind::Method),
        ],
        &[],
    );
    let plan = plan_proofs(&d, &set(&[""]), &BTreeSet::new());
    assert_eq!(plan.tests, Vec::new());
    assert_eq!(plan.unprovable, Vec::new());
}

/// A test file outside any crate's `src/` or `tests/` has no target.
#[test]
fn plan_reports_a_test_without_a_crate() {
    let stray = key("scripts/check_tests.rs", "works", SymbolKind::Fn);
    let plan = plan_proofs(
        &diff(std::slice::from_ref(&stray), &[]),
        &set(&["crates/a"]),
        &BTreeSet::new(),
    );
    assert_eq!(plan.unprovable, vec![(stray, Unprovable::NoCrate)]);
}

/// The red tree takes only test files from the head; changed source files
/// stay at their base version, so the old code is what the tests run on.
#[test]
fn red_tree_takes_only_test_files() {
    let changed = set(&[
        "src/store.rs",
        "src/store_tests.rs",
        "tests/api.rs",
        "Cargo.toml",
    ]);
    let plan = plan_proofs(&SymbolDiff::default(), &set(&[""]), &changed);
    assert_eq!(plan.red_files, set(&["src/store_tests.rs", "tests/api.rs"]));
}

/// A proof is merged into its test's own walkthrough node (same id, line
/// range kept), carries the proofs tag and the test's status, is a risk
/// exactly when the proof is one, and points at the test file only when it
/// is in the review; the weaker build badge differs from the full one.
#[test]
fn proof_node_replaces_the_test_node() {
    let key = key("src/store_tests.rs", "saves", SymbolKind::Fn);
    let lines = Some(LineSpan { start: 3, end: 6 });
    let test = TestNode {
        key: &key,
        lines,
        status: Some("added"),
        in_review: true,
    };
    let green = proof_node(&test, Proof::RedGreen);
    assert_eq!(green["id"], crate::walkthrough::symbol_node_id(&key));
    assert_eq!(green["title"], "saves · L3–6 · Red→Green");
    assert_eq!(green["kind"], "tip");
    assert_eq!(green["tags"], serde_json::json!(["added", PROOFS_TAG]));
    assert_eq!(green["target"]["file"], "src/store_tests.rs");
    let weak = proof_node(&test, Proof::RedGreenCompile);
    assert_ne!(weak["title"], green["title"]);
    let outside = TestNode {
        in_review: false,
        status: None,
        ..test
    };
    let none = proof_node(&outside, Proof::NoProof);
    assert_eq!(none["kind"], "risk");
    assert_eq!(none["tags"], serde_json::json!([PROOFS_TAG, "risk"]));
    assert_eq!(none["target"]["kind"], "none");
}

/// Ruvi refuses the whole update for one title that is too long.
#[test]
fn a_long_test_name_leaves_room_for_its_badge() {
    let key = key("src/store_tests.rs", &"long_".repeat(30), SymbolKind::Fn);
    let test = TestNode {
        key: &key,
        lines: Some(LineSpan { start: 3, end: 6 }),
        status: Some("added"),
        in_review: true,
    };
    let node = proof_node(&test, Proof::RedGreenCompile);
    let title = node["title"].as_str().unwrap();
    assert_eq!(
        title.chars().count(),
        crate::walkthrough::MAX_NODE_TITLE_CHARS
    );
    assert!(title.ends_with("… · Red→Green (build)"), "{title}");
}

/// The structured record keeps what a summary needs: test, lines, a stable
/// result id and the badge, with the weak badge distinguishable.
#[test]
fn proof_record_is_structured() {
    let key = key("src/store_tests.rs", "saves", SymbolKind::Fn);
    let test = TestNode {
        key: &key,
        lines: Some(LineSpan { start: 3, end: 6 }),
        status: None,
        in_review: true,
    };
    let record = proof_record(&test, Proof::RedGreenCompile);
    assert_eq!(record["qualname"], "saves");
    assert_eq!(record["lines"], serde_json::json!({ "start": 3, "end": 6 }));
    assert_eq!(record["result"], "red_green_build");
    assert_ne!(
        record["result"],
        proof_record(&test, Proof::RedGreen)["result"]
    );
}

/// The gates node lists every gate and turns into a risk when one did not
/// pass.
#[test]
fn gate_node_shape() {
    let all = GATES.map(|g| (g, GateResult::Passed));
    let ok = gate_node(&all);
    assert_eq!(ok["body"], "The format, lints and tests all passed.");
    assert_eq!(ok["id"], GATES_NODE_ID);
    assert_eq!(ok["kind"], "tip");
    let body = ok["body"].as_str().unwrap();
    for gate in GATES {
        assert!(body.contains(gate.name), "{body}");
    }
    let mut some = all;
    some[1].1 = GateResult::Failed;
    let bad = gate_node(&some);
    assert_eq!(bad["kind"], "risk");
    assert!(bad["body"].as_str().unwrap().contains("lints: failed"));
}

/// A test that only failed before because it did not build goes in its own
/// group, so Ruvi's count of full proofs never includes the weaker one
/// (2026-12-23).
#[test]
fn build_only_proofs_get_their_own_group() {
    assert_eq!(group_of(Proof::RedGreenCompile), BUILD_ONLY_GROUP);
    assert_eq!(group_of(Proof::RedGreen), TESTS_GROUP);
    assert_eq!(group_of(Proof::NoProof), TESTS_GROUP);
    let groups = test_groups([Proof::RedGreenCompile, Proof::RedGreen]);
    let labels: Vec<&str> = groups.iter().filter_map(|g| g["label"].as_str()).collect();
    assert_eq!(labels, [TESTS_GROUP, BUILD_ONLY_GROUP]);
    assert_eq!(test_groups([Proof::NoProof]).len(), 1);
    assert_eq!(test_groups([]), Vec::<serde_json::Value>::new());
}

/// Verifies that a test that only changed place gets no proof: it passes on
/// both sides by design, which would read as "No proof".
#[test]
fn a_moved_test_gets_no_proof() {
    let new = key("tests/api.rs", "works", SymbolKind::Fn);
    let old = key("tests/old.rs", "works", SymbolKind::Fn);
    let mut moved = diff(std::slice::from_ref(&new), &[]);
    moved.moved_symbols.insert(new, old);
    let plan = plan_proofs(&moved, &set(&[""]), &set(&["tests/api.rs"]));
    assert!(plan.tests.is_empty() && plan.unprovable.is_empty());
}

/// A gate that fails without the change too is still a risk, and says so.
#[test]
fn a_gate_that_already_failed_says_so() {
    let mut results = GATES.map(|g| (g, GateResult::Passed));
    results[1].1 = GateResult::AlreadyFailing;
    let node = gate_node(&results);
    assert_eq!(node["kind"], "risk");
    let body = node["body"].as_str().unwrap();
    assert!(body.contains("it also fails without this change"), "{body}");
}

/// Work that could not be joined is a risk in the place of the checks, never
/// a pass, and names each file.
#[test]
fn untested_work_is_a_risk() {
    let node = untested_node(&[("a.rs".into(), "line conflict on both sides".into())]);
    assert_eq!(node["id"], GATES_NODE_ID);
    assert_eq!(node["kind"], "risk");
    let body = node["body"].as_str().unwrap();
    assert!(
        body.contains("a.rs: line conflict on both sides."),
        "{body}"
    );
}
