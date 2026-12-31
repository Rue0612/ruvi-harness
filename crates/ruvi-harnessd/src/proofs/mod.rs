//! Red→Green test proofs and rule-gate badges
//! (`docs/test-proofs-design.md`).
//!
//! This module decides, from data alone, which tests of a turn can be proven,
//! which files the red tree takes from the head, what a test run's output
//! says, and what a pair of runs proves. Running the tests in Zone C and
//! showing the results are done by its callers.

mod flow;
mod plan;
pub mod run;

pub use self::flow::{
    BUILD_ONLY_GROUP, GATES_NODE_ID, PROOFS_TAG, TESTS_GROUP, TestNode, gate_node, group_of,
    proof_node, proof_record, test_groups, untested_node,
};
pub use self::plan::{PlannedTest, ProofPlan, TestTarget, Unprovable, plan_proofs};
pub(crate) use self::plan::{is_test, locate};

/// What one test did in one run of `cargo test`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestRun {
    /// libtest reported the test `ok`.
    Passed,
    /// libtest reported the test `FAILED`.
    Failed,
    /// The test target did not build, so the test never ran.
    BuildFailed,
    /// The build succeeded but no test by that path ran (absent or ignored).
    NotFound,
    /// The run was stopped (time limit) before libtest reported the test.
    Unfinished,
}

/// What a test's runs on the red and head trees prove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proof {
    /// Fails on the old code, passes on the new code.
    RedGreen,
    /// Does not build against the old code, passes on the new code: proves
    /// only that the test needs the new code (2026-12-21: its own,
    /// weaker badge).
    RedGreenCompile,
    /// Passes on both: the test does not catch the change.
    NoProof,
    /// Does not pass on the new code.
    Failing,
    /// Cannot be proven, and why.
    NotProvable(Unprovable),
    /// A run was stopped before the test reported.
    Unfinished,
}

impl Proof {
    /// A stable id of the result for structured data.
    #[must_use]
    pub const fn result_id(self) -> &'static str {
        match self {
            Self::RedGreen => "red_green",
            Self::RedGreenCompile => "red_green_build",
            Self::NoProof => "no_proof",
            Self::Failing => "failing",
            Self::NotProvable(_) => "not_provable",
            Self::Unfinished => "unfinished",
        }
    }

    /// Whether the test is not proven (a `risk` node). **Safest:** a test
    /// that could not be proven or did not finish is a risk too, because
    /// Ruvi counts every node of the tests group that is not a risk as
    /// proven, and that count must never be higher than the truth.
    #[must_use]
    pub const fn is_risk(self) -> bool {
        matches!(
            self,
            Self::NoProof | Self::Failing | Self::NotProvable(_) | Self::Unfinished
        )
    }
}

/// What the runs prove, or `None` when no test by that path exists in the
/// head (a helper `fn` in a test module, not a test).
#[must_use]
pub const fn classify(red: TestRun, head: TestRun) -> Option<Proof> {
    let proof = match (head, red) {
        (TestRun::NotFound, _) => return None,
        (TestRun::Unfinished, _) | (TestRun::Passed, TestRun::Unfinished) => Proof::Unfinished,
        (TestRun::Failed | TestRun::BuildFailed, _) => Proof::Failing,
        (TestRun::Passed, TestRun::Failed) => Proof::RedGreen,
        (TestRun::Passed, TestRun::BuildFailed) => Proof::RedGreenCompile,
        (TestRun::Passed, TestRun::Passed) => Proof::NoProof,
        (TestRun::Passed, TestRun::NotFound) => Proof::NotProvable(Unprovable::NotInOldCode),
    };
    Some(proof)
}

/// libtest's line prefix for one test's result.
const LIBTEST_PREFIX: &str = "test ";
/// libtest's separator between a test's path and its result.
const LIBTEST_SEPARATOR: &str = " ... ";
/// libtest's result word for a passing test.
const LIBTEST_OK: &str = "ok";
/// libtest's result word for a failing test.
const LIBTEST_FAILED: &str = "FAILED";

/// What `cargo test` output says about the test at `test_path`, given the
/// run's exit code (`None` when it was stopped). The output is untrusted:
/// only whole result lines naming exactly `test_path` count.
#[must_use]
pub fn parse_test_run(output: &str, test_path: &str, exit_code: Option<i32>) -> TestRun {
    for line in output.lines() {
        let Some(rest) = line.strip_prefix(LIBTEST_PREFIX) else {
            continue;
        };
        let Some((path, result)) = rest.rsplit_once(LIBTEST_SEPARATOR) else {
            continue;
        };
        if path != test_path {
            continue;
        }
        match result.trim_end() {
            LIBTEST_OK => return TestRun::Passed,
            LIBTEST_FAILED => return TestRun::Failed,
            _ => {}
        }
    }
    match exit_code {
        None => TestRun::Unfinished,
        Some(0) => TestRun::NotFound,
        Some(_) => TestRun::BuildFailed,
    }
}

/// One deterministic check on the head tree (2026-12-21: three fixed
/// gates, never taken from the repository).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gate {
    /// Short name on the badge.
    pub name: &'static str,
    /// `cargo` arguments, run through the `shell_cargo` policy in Zone C.
    pub args: &'static [&'static str],
}

/// The gates, in the order they run and show.
pub const GATES: [Gate; 3] = [
    Gate {
        name: "format",
        args: &["fmt", "--all", "--check"],
    },
    Gate {
        name: "lints",
        args: &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
    },
    Gate {
        name: "tests",
        args: &["test", "--workspace"],
    },
];

/// How a gate ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateResult {
    /// Exit code 0.
    Passed,
    /// Any other exit code.
    Failed,
    /// Failed, and fails without the agent's change too.
    AlreadyFailing,
    /// Cargo built nothing, because a crate is not on this computer.
    MissingCrate,
    /// Stopped before it exited.
    Unfinished,
}

impl GateResult {
    /// The result of a run with `exit_code` (`None` when it was stopped).
    #[must_use]
    pub const fn from_exit(exit_code: Option<i32>) -> Self {
        match exit_code {
            Some(0) => Self::Passed,
            Some(_) => Self::Failed,
            None => Self::Unfinished,
        }
    }
}

#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod tests;
