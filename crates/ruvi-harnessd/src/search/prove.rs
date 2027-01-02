//! Runs the test of each problem that an AI found, on the new code and on the
//! old one (`docs/reviewer-design.md` §5). This module decides from data
//! alone; the scratch worktree and Zone C are its caller's, behind
//! [`ProvingTree`].

use std::collections::BTreeMap;

use collective::cartography::arch_diff::SymbolKey;
use collective::cartography::symbol::SymbolKind;
use ruvi_harness_sandbox::{CanaryRegistry, CargoShimDecision, classify_cargo};
use serde::Serialize;

use crate::agent_zone_c::ConsoleRun;
use crate::explain::sanitize;
use crate::proofs::run::{CrateInfo, test_args};
use crate::proofs::{TestRun, locate, parse_test_run};
use crate::walkthrough::clip;

/// The test's module and its name, which no project uses.
const MODULE: &str = "ruvi_finding";
const TEST: &str = "it_holds";
/// What Rust prints before the place of a panic.
const PANICKED_AT: &str = "panicked at ";
/// The lines under it that say what `assert_eq!` compared.
const COMPARED: [&str; 2] = ["left: ", "right: "];
/// Longest of the failed line, and of each side, in characters.
const MAX_FAILED_CHARS: usize = 100;
const MAX_SIDE_CHARS: usize = 40;

/// Which code a test runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Before the change.
    Old,
    /// After it.
    New,
}

/// The scratch worktree that the tests run in.
pub trait ProvingTree {
    /// Restores the tree to the code of `side`, then writes `text` at `path`.
    ///
    /// # Errors
    /// A line saying why the tree could not be prepared.
    fn prepare(&self, side: Side, path: &str, text: &str) -> Result<(), String>;

    /// Runs `cargo args` at the root of the tree.
    ///
    /// # Errors
    /// A line saying why the run could not start.
    fn cargo(&self, args: &[String]) -> Result<ConsoleRun, String>;
}

/// The test of a problem, and the file it goes in.
#[derive(Clone, Debug)]
pub struct Claim {
    /// The file, from the root of the repository.
    pub path: String,
    /// The statements of the test.
    pub test: String,
    /// The file before the change, if it was there.
    pub old: Option<String>,
    /// The file after it, if it still is there.
    pub new: Option<String>,
}

/// What the runs of a test show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    /// It passed on the old code and fails on the new one.
    FailsNow,
    /// It fails on the new code, and doesn't build on the old one: only the AI
    /// says what is right.
    FailsOnNew,
    /// It fails on both.
    NotFromChange,
    /// It passes on the new code, so it shows no problem.
    Passes,
    /// It doesn't build, didn't end, or not always says the same.
    Unproven,
}

/// What the runs of one test show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Verdict {
    /// The result.
    pub outcome: Outcome,
    /// The line of the test that fails on the new code, and what it compared.
    pub failed: Option<String>,
}

/// Runs each of `claims`, checking every claim on the new code before any on
/// the old one, and returns verdicts in the order of `claims`. Also returns
/// why commands could not run.
pub fn prove(
    claims: &[Claim],
    crates: &BTreeMap<String, CrateInfo>,
    tree: &dyn ProvingTree,
    secrets: &CanaryRegistry,
) -> (Vec<Verdict>, Vec<String>) {
    let mut errors = Vec::new();
    let new_runs: Vec<_> = claims
        .iter()
        .map(|claim| run_side(claim, Side::New, crates, tree, &mut errors))
        .collect();
    let verdicts = claims
        .iter()
        .zip(new_runs)
        .map(|(claim, (new, output))| {
            finish_verdict(claim, new, &output, crates, tree, secrets, &mut errors)
        })
        .collect();
    (verdicts, errors)
}

fn run_side(
    claim: &Claim,
    side: Side,
    crates: &BTreeMap<String, CrateInfo>,
    tree: &dyn ProvingTree,
    errors: &mut Vec<String>,
) -> (TestRun, String) {
    twice(claim, side, crates, tree).unwrap_or_else(|why| {
        errors.push(why);
        (TestRun::Unfinished, String::new())
    })
}

fn finish_verdict(
    claim: &Claim,
    new: TestRun,
    output: &str,
    crates: &BTreeMap<String, CrateInfo>,
    tree: &dyn ProvingTree,
    secrets: &CanaryRegistry,
    errors: &mut Vec<String>,
) -> Verdict {
    let only = |outcome| Verdict {
        outcome,
        failed: None,
    };
    match new {
        TestRun::Failed => {}
        TestRun::Passed => return only(Outcome::Passes),
        _ => return only(Outcome::Unproven),
    }
    let outcome = match run_side(claim, Side::Old, crates, tree, errors).0 {
        TestRun::Passed => Outcome::FailsNow,
        TestRun::BuildFailed => Outcome::FailsOnNew,
        TestRun::Failed => Outcome::NotFromChange,
        TestRun::NotFound | TestRun::Unfinished => Outcome::Unproven,
    };
    let failed = failed_line(output, claim, secrets);
    Verdict { outcome, failed }
}

/// What the test of `claim` does on the code of `side` when it runs twice, and
/// what the first run printed. Two different results count as none.
fn twice(
    claim: &Claim,
    side: Side,
    crates: &BTreeMap<String, CrateInfo>,
    tree: &dyn ProvingTree,
) -> Result<(TestRun, String), String> {
    let code = match side {
        Side::Old => &claim.old,
        Side::New => &claim.new,
    };
    let Some(code) = code else {
        return Ok((TestRun::BuildFailed, String::new()));
    };
    let key = SymbolKey {
        path: claim.path.clone(),
        qualname: format!("{MODULE}::{TEST}"),
        kind: SymbolKind::Fn,
    };
    let test = locate(&key, &crates.keys().cloned().collect());
    let args = test.as_ref().and_then(|test| {
        let info = crates.get(&test.crate_dir)?;
        test_args(info, &test.target, &[test])
    });
    let (Some(test), Some(args)) = (test, args) else {
        return Ok((TestRun::NotFound, String::new()));
    };
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let args = match classify_cargo(&words) {
        CargoShimDecision::Run { args, .. } => args,
        CargoShimDecision::Deny { message } => return Err(message.to_owned()),
    };
    tree.prepare(side, &claim.path, &with_test(code, &claim.test))?;
    let run = || {
        let run = tree.cargo(&args)?;
        let exit = if run.timed_out { None } else { run.exit_code };
        let result = parse_test_run(&run.stdout, &test.test_path, exit);
        Ok::<_, String>((result, run.stdout))
    };
    let (first, output) = run()?;
    let ran = matches!(first, TestRun::Passed | TestRun::Failed);
    let same = !ran || run()?.0 == first;
    let result = if same { first } else { TestRun::Unfinished };
    Ok((result, output))
}

/// `code` with a module at its end that holds `test`.
fn with_test(code: &str, test: &str) -> String {
    format!("{}{test}\n    }}\n}}\n", before_test(code))
}

fn before_test(code: &str) -> String {
    format!(
        "{code}\n\n#[cfg(test)]\n#[allow(warnings)]\nmod {MODULE} {{\n    use super::*;\n\n    \
         #[test]\n    fn {TEST}() {{\n"
    )
}

/// The line of the test of `claim` that failed, by what its run printed. The
/// output is untrusted: it only picks a line and adds two short values.
fn failed_line(output: &str, claim: &Claim, secrets: &CanaryRegistry) -> Option<String> {
    let mut lines = output.lines();
    let number = lines.find_map(|line| {
        let place = line.split_once(PANICKED_AT)?.1.trim_end_matches(':');
        let (place, _column) = place.rsplit_once(':')?;
        let (path, number) = place.rsplit_once(':')?;
        claim.path.ends_with(path).then(|| number.parse().ok())?
    })?;
    let first = before_test(claim.new.as_deref()?).lines().count() + 1;
    let at = usize::checked_sub(number, first)?;
    let mut failed = clip(claim.test.lines().nth(at)?.trim(), MAX_FAILED_CHARS);
    let sides = lines.take_while(|line| !line.contains(PANICKED_AT));
    let sides: Vec<String> = sides
        .map(str::trim)
        .filter(|line| COMPARED.iter().any(|side| line.starts_with(side)))
        .take(COMPARED.len())
        .map(|line| clip(line, MAX_SIDE_CHARS))
        .collect();
    if !sides.is_empty() {
        failed = format!("{failed} ({})", sides.join(", "));
    }
    sanitize(&failed, secrets).ok()
}

#[cfg(test)]
#[path = "prove_tests.rs"]
mod tests;
