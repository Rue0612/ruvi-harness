//! Runs a [`ProofPlan`] through a console that knows the red and head
//! scratch worktrees, and turns the runs into proofs (design §4–§5).
//!
//! The console is the only thing that executes; every command it gets has
//! passed the `shell_cargo` policy ([`classify_cargo`]) first.

use std::collections::BTreeMap;

use collective::cartography::arch_diff::SymbolKey;
use ruvi_harness_sandbox::{CargoShimDecision, classify_cargo};

use super::{
    GATES, Gate, GateResult, PlannedTest, Proof, ProofPlan, TestRun, TestTarget, Unprovable,
    classify, parse_test_run,
};
use crate::agent_shell_cargo::stopped_without_crate;
use crate::agent_zone_c::ConsoleRun;

/// Which scratch worktree a command runs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Base code with the head's test files.
    Red,
    /// The head of the turn.
    Head,
    /// Everything but the turn's change.
    Before,
}

/// Runs `cargo` with exactly the given arguments in one side's Zone C.
pub trait ProofConsole {
    /// Runs `cargo args` at the root of `side`'s scratch worktree.
    ///
    /// # Errors
    /// A line saying why the run could not start.
    fn cargo(&self, side: Side, args: &[String]) -> Result<ConsoleRun, String>;
}

/// What the head tree says about one crate directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrateInfo {
    /// `package.name` of its `Cargo.toml`, already checked to be a plain
    /// cargo name; `None` for a virtual manifest.
    pub package: Option<String>,
    /// It has `src/lib.rs`.
    pub has_lib: bool,
    /// It has `src/main.rs` or files under `src/bin/`.
    pub has_bins: bool,
}

/// One test's proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestProof {
    /// The test.
    pub key: SymbolKey,
    /// What its runs prove.
    pub proof: Proof,
}

/// Everything the review map shows for a turn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProofReport {
    /// One entry per test that exists in the head, in plan order, then the
    /// tests that cannot be proven.
    pub proofs: Vec<TestProof>,
    /// Gate results, in [`GATES`] order; empty when the gates did not run.
    pub gates: Vec<(Gate, GateResult)>,
    /// Commands that could not start or were refused, one line each.
    pub errors: Vec<String>,
}

/// Separates cargo's options from the test harness's.
const HARNESS_ARGS: &str = "--";
/// libtest's flag that matches a filter only as a whole test path.
const EXACT_ARG: &str = "--exact";

/// Runs `plan` on both sides, and the gates on the head when `gates` is set.
pub fn run_proofs(
    plan: &ProofPlan,
    crates: &BTreeMap<String, CrateInfo>,
    console: &dyn ProofConsole,
    gates: bool,
) -> ProofReport {
    let mut report = ProofReport::default();
    let mut groups: BTreeMap<(&str, &TestTarget), Vec<&PlannedTest>> = BTreeMap::new();
    for test in &plan.tests {
        groups
            .entry((test.crate_dir.as_str(), &test.target))
            .or_default()
            .push(test);
    }
    let mut unprovable = plan.unprovable.clone();
    for ((crate_dir, target), tests) in groups {
        let Some(args) = crates
            .get(crate_dir)
            .and_then(|c| test_args(c, target, &tests))
        else {
            unprovable.extend(tests.iter().map(|t| (t.key.clone(), Unprovable::NoCrate)));
            continue;
        };
        let red = run_policy(console, Side::Red, &args, &mut report.errors);
        let head = run_policy(console, Side::Head, &args, &mut report.errors);
        if [&red, &head]
            .into_iter()
            .flatten()
            .any(stopped_without_crate)
        {
            let why = Unprovable::MissingCrate;
            unprovable.extend(tests.iter().map(|t| (t.key.clone(), why)));
            continue;
        }
        for test in tests {
            let red = outcome(red.as_ref(), &test.test_path);
            let head = outcome(head.as_ref(), &test.test_path);
            if let Some(proof) = classify(red, head) {
                report.proofs.push(TestProof {
                    key: test.key.clone(),
                    proof,
                });
            }
        }
    }
    report
        .proofs
        .extend(unprovable.into_iter().map(|(key, why)| TestProof {
            key,
            proof: Proof::NotProvable(why),
        }));
    if gates {
        for gate in GATES {
            let args: Vec<String> = gate.args.iter().map(|&a| a.to_owned()).collect();
            let run = run_policy(console, Side::Head, &args, &mut report.errors);
            let result = run.map_or(GateResult::Unfinished, |r| {
                if stopped_without_crate(&r) {
                    GateResult::MissingCrate
                } else {
                    GateResult::from_exit(exit_of(&r))
                }
            });
            let result = if result == GateResult::Failed {
                blame(console, &args, &mut report.errors)
            } else {
                result
            };
            report.gates.push((gate, result));
        }
    }
    report
}

/// Whether a gate that failed on the head fails without the change too.
fn blame(console: &dyn ProofConsole, args: &[String], errors: &mut Vec<String>) -> GateResult {
    let before = run_policy(console, Side::Before, args, errors);
    match before.map(|run| GateResult::from_exit(exit_of(&run))) {
        Some(GateResult::Failed) => GateResult::AlreadyFailing,
        _ => GateResult::Failed,
    }
}

/// `cargo test` arguments for `tests` of one target, or `None` when the
/// crate has no package or no target of that kind.
pub(crate) fn test_args(
    info: &CrateInfo,
    target: &TestTarget,
    tests: &[&PlannedTest],
) -> Option<Vec<String>> {
    let package = info.package.as_ref()?;
    let mut args = vec!["test".to_owned(), "-p".to_owned(), package.clone()];
    match target {
        TestTarget::Unit => {
            if !info.has_lib && !info.has_bins {
                return None;
            }
            if info.has_lib {
                args.push("--lib".to_owned());
            }
            if info.has_bins {
                args.push("--bins".to_owned());
            }
        }
        TestTarget::Integration(name) => {
            args.extend(["--test".to_owned(), name.clone()]);
        }
    }
    args.extend([HARNESS_ARGS.to_owned(), EXACT_ARG.to_owned()]);
    args.extend(tests.iter().map(|t| t.test_path.clone()));
    Some(args)
}

/// Runs `args` on `side` only if the `shell_cargo` policy allows them, with
/// exactly the arguments the policy returns.
fn run_policy(
    console: &dyn ProofConsole,
    side: Side,
    args: &[String],
    errors: &mut Vec<String>,
) -> Option<ConsoleRun> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let args = match classify_cargo(&words) {
        CargoShimDecision::Run { args, .. } => args,
        CargoShimDecision::Deny { message } => {
            errors.push(format!("cargo {}: {message}", words.join(" ")));
            return None;
        }
    };
    match console.cargo(side, &args) {
        Ok(run) => Some(run),
        Err(line) => {
            errors.push(line);
            None
        }
    }
}

/// The exit code, or `None` when the run was stopped.
const fn exit_of(run: &ConsoleRun) -> Option<i32> {
    if run.timed_out { None } else { run.exit_code }
}

/// What a run says about one test; a run that never started is unfinished.
fn outcome(run: Option<&ConsoleRun>, test_path: &str) -> TestRun {
    run.map_or(TestRun::Unfinished, |run| {
        parse_test_run(&run.stdout, test_path, exit_of(run))
    })
}

/// Longest accepted package name, in bytes (crates.io's limit).
const MAX_PACKAGE_NAME_BYTES: usize = 64;

/// `package.name` of a `Cargo.toml`, when it is a plain cargo name (ASCII
/// letters, digits, `-`, `_`, not starting with `-`), so it can never read
/// as an option or reach the command line as anything but a name.
#[must_use]
pub fn package_name(manifest: &str) -> Option<String> {
    let value: toml::Table = manifest.parse().ok()?;
    let name = value.get("package")?.get("name")?.as_str()?;
    let plain = !name.is_empty()
        && name.len() <= MAX_PACKAGE_NAME_BYTES
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    plain.then(|| name.to_owned())
}
