//! Breaks each target in the scratch worktree and runs the tests that reach
//! it. Every command has passed the `shell_cargo` policy.

use std::collections::{BTreeMap, BTreeSet};

use collective::cartography::stubs::{FnStubs, Stub};
use ruvi_harness_sandbox::{CargoShimDecision, classify_cargo};

use super::Target;
use crate::agent_zone_c::ConsoleRun;
use crate::proofs::run::{CrateInfo, test_args};
use crate::proofs::{PlannedTest, TestRun, TestTarget, parse_test_run};

/// cargo's flag that builds the tests without running them.
const NO_RUN_ARG: &str = "--no-run";
/// Separates cargo's options from the test harness's.
const HARNESS_ARGS: &str = "--";

/// Which time limit a command gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The unbroken code: the first build starts from nothing.
    Baseline,
    /// One broken body: incremental, and a loop must not run for long.
    Mutant,
}

/// The scratch worktree the mutants run in.
pub trait MutationTree {
    /// Restores the tree to the reviewed code, then writes `broken` (a path
    /// and its whole text) over it.
    ///
    /// # Errors
    /// A line saying why the tree could not be prepared.
    fn prepare(&self, broken: Option<(&str, &str)>) -> Result<(), String>;

    /// Runs `cargo args` at the root of the tree.
    ///
    /// # Errors
    /// A line saying why the run could not start.
    fn cargo(&self, phase: Phase, args: &[String]) -> Result<ConsoleRun, String>;
}

/// The reviewed text of a file and the bodies that can be broken in it.
#[derive(Clone, Debug)]
pub struct Source {
    /// The file's text.
    pub text: String,
    /// What the parser helper suggests, already validated against `text`.
    pub functions: Vec<FnStubs>,
}

/// What breaking one function showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Each broken body that built made a test fail.
    Caught,
    /// Every test passed with this body.
    Survived(Stub),
    /// No broken body built.
    NotBuilt,
    /// A run hit its time limit or could not start.
    Unfinished,
}

/// Everything one mutation run found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// One entry per tested function, by index into the targets.
    pub results: Vec<(usize, Outcome)>,
    /// Functions whose tests did not pass before anything was broken.
    pub no_passing_test: usize,
    /// Functions past the limit.
    pub left_out: usize,
    /// Commands that could not start or were refused.
    pub errors: Vec<String>,
}

/// A crate directory and test target: one `cargo test` command.
type Group<'a> = (&'a str, &'a TestTarget);

struct Runner<'a> {
    crates: &'a BTreeMap<String, CrateInfo>,
    tree: &'a dyn MutationTree,
    errors: Vec<String>,
}

/// Breaks up to `limit` of `targets`, in order. `sources` maps a path to its
/// text and bodies.
pub fn run_mutation(
    targets: &[Target],
    sources: &BTreeMap<String, Source>,
    crates: &BTreeMap<String, CrateInfo>,
    tree: &dyn MutationTree,
    limit: usize,
) -> Report {
    let mut runner = Runner {
        crates,
        tree,
        errors: Vec::new(),
    };
    let mut report = Report::default();
    let breakable: Vec<(usize, &Source, &FnStubs)> = targets
        .iter()
        .enumerate()
        .filter_map(|(i, target)| {
            let source = sources.get(&target.key.path)?;
            only_one(source, target).map(|f| (i, source, f))
        })
        .collect();
    let tests: BTreeMap<&str, &PlannedTest> = breakable
        .iter()
        .flat_map(|(i, ..)| &targets[*i].tests)
        .map(|t| (t.test_path.as_str(), t))
        .collect();
    let all: Vec<&PlannedTest> = tests.into_values().collect();
    let passing = runner.baseline(&all);
    let mut tested = 0;
    for (i, source, function) in breakable {
        let target = &targets[i];
        let tests: Vec<&PlannedTest> = target
            .tests
            .iter()
            .filter(|t| passing.contains(&identity(t)))
            .collect();
        if tests.is_empty() {
            report.no_passing_test += 1;
        } else if tested == limit {
            report.left_out += 1;
        } else {
            tested += 1;
            let outcome = runner.mutate(&target.key.path, source, function, &tests);
            report.results.push((i, outcome));
        }
    }
    report.errors = runner.errors;
    report
}

/// The one breakable body of `target`. Two symbols with one name (`cfg`
/// variants) can't be told apart, so neither is broken.
fn only_one<'a>(source: &'a Source, target: &Target) -> Option<&'a FnStubs> {
    let mut found = source
        .functions
        .iter()
        .filter(|f| f.qualname == target.key.qualname && f.kind == target.key.kind);
    found.next().filter(|_| found.next().is_none())
}

fn identity(test: &PlannedTest) -> (String, TestTarget, String) {
    (
        test.crate_dir.clone(),
        test.target.clone(),
        test.test_path.clone(),
    )
}

fn grouped<'a>(tests: &[&'a PlannedTest]) -> BTreeMap<Group<'a>, Vec<&'a PlannedTest>> {
    let mut groups: BTreeMap<Group<'a>, Vec<&PlannedTest>> = BTreeMap::new();
    for test in tests {
        groups
            .entry((test.crate_dir.as_str(), &test.target))
            .or_default()
            .push(test);
    }
    groups
}

impl Runner<'_> {
    /// The tests that pass on the reviewed code. Only they can tell a broken
    /// body apart.
    fn baseline(&mut self, tests: &[&PlannedTest]) -> BTreeSet<(String, TestTarget, String)> {
        let mut passing = BTreeSet::new();
        if tests.is_empty() || !self.prepare(None) {
            return passing;
        }
        for ((crate_dir, target), tests) in grouped(tests) {
            let Some(args) = self.args(crate_dir, target, &tests) else {
                continue;
            };
            let Some(run) = self.cargo(Phase::Baseline, &args) else {
                continue;
            };
            let exit = if run.timed_out { None } else { run.exit_code };
            passing.extend(
                tests
                    .iter()
                    .filter(|t| parse_test_run(&run.stdout, &t.test_path, exit) == TestRun::Passed)
                    .map(|t| identity(t)),
            );
        }
        passing
    }

    fn mutate(
        &mut self,
        path: &str,
        source: &Source,
        function: &FnStubs,
        tests: &[&PlannedTest],
    ) -> Outcome {
        let mut built = false;
        let mut unfinished = false;
        for &stub in &function.stubs {
            let Some(broken) = replace(&source.text, function, stub) else {
                continue;
            };
            if !self.prepare(Some((path, &broken))) {
                unfinished = true;
                continue;
            }
            match self.run_broken(tests) {
                Broken::Caught => built = true,
                Broken::Passed => return Outcome::Survived(stub),
                Broken::NotBuilt => {}
                Broken::Unfinished => unfinished = true,
            }
        }
        match (unfinished, built) {
            (true, _) => Outcome::Unfinished,
            (false, true) => Outcome::Caught,
            (false, false) => Outcome::NotBuilt,
        }
    }

    /// Builds first, so that a failing exit code after it means a test
    /// failed, even one that aborted before libtest reported it.
    fn run_broken(&mut self, tests: &[&PlannedTest]) -> Broken {
        let mut commands = Vec::new();
        for ((crate_dir, target), tests) in grouped(tests) {
            let Some(args) = self.args(crate_dir, target, &tests) else {
                return Broken::Unfinished;
            };
            commands.push(args);
        }
        for args in &commands {
            let mut build: Vec<String> = args
                .iter()
                .take_while(|a| *a != HARNESS_ARGS)
                .cloned()
                .collect();
            build.push(NO_RUN_ARG.to_owned());
            match self.cargo(Phase::Mutant, &build) {
                Some(run) if run.timed_out || run.exit_code.is_none() => return Broken::Unfinished,
                Some(run) if run.exit_code != Some(0) => return Broken::NotBuilt,
                Some(_) => {}
                None => return Broken::Unfinished,
            }
        }
        for args in &commands {
            match self.cargo(Phase::Mutant, args) {
                Some(run) if run.timed_out || run.exit_code.is_none() => return Broken::Unfinished,
                Some(run) if run.exit_code != Some(0) => return Broken::Caught,
                Some(_) => {}
                None => return Broken::Unfinished,
            }
        }
        Broken::Passed
    }

    fn args(
        &self,
        crate_dir: &str,
        target: &TestTarget,
        tests: &[&PlannedTest],
    ) -> Option<Vec<String>> {
        test_args(self.crates.get(crate_dir)?, target, tests)
    }

    fn prepare(&mut self, broken: Option<(&str, &str)>) -> bool {
        self.tree
            .prepare(broken)
            .map_err(|line| self.errors.push(line))
            .is_ok()
    }

    fn cargo(&mut self, phase: Phase, args: &[String]) -> Option<ConsoleRun> {
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        let args = match classify_cargo(&words) {
            CargoShimDecision::Run { args, .. } => args,
            CargoShimDecision::Deny { message } => {
                self.errors
                    .push(format!("cargo {}: {message}", words.join(" ")));
                return None;
            }
        };
        self.tree
            .cargo(phase, &args)
            .map_err(|line| self.errors.push(line))
            .ok()
    }
}

/// How one broken body ended.
enum Broken {
    Caught,
    Passed,
    NotBuilt,
    Unfinished,
}

/// `text` with the body of `function` replaced by `stub`.
fn replace(text: &str, function: &FnStubs, stub: Stub) -> Option<String> {
    let start = usize::try_from(function.start).ok()?;
    let end = usize::try_from(function.end).ok()?;
    Some(format!(
        "{}{}{}",
        text.get(..start)?,
        stub.body(),
        text.get(end..)?
    ))
}
