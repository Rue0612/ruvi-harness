//! What an agent's test runs showed: tests that passed don't run again on the
//! same files (decision 0122), and the project's memory records whether they
//! passed (`docs/memory-design.md` §5). How surprising a result is comes from
//! these.
//!
//! The log gets hashes only: which command, which files, passed or not.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use collective::compact::libtest::compact_test_output;
use collective::memory::events::Evidence;
use collective::memory::history::millibits;
use collective::memory::scoring::is_promotable;
use collective::memory::store::{Observed, StoredNote, command_key};
use collective::verify::fingerprint::Fingerprint;

use crate::agent_shell_git::ShellGit;
use crate::agent_stats::now_ms;
use crate::agent_test_note::{WorkSource, broke};
use crate::agent_verify_steps::Snapshot;
use crate::agent_zone_c::{CommandConsole, ConsoleRun};
use crate::log::say;
use crate::project_memory::ProjectMemory;

/// Exit code of tests that all passed.
const EXIT_OK: i32 = 0;
/// Most failed tests that are told apart in one run.
const MAX_FAILED: usize = 32;

/// Watches the test runs of one agent.
#[derive(Debug)]
pub struct TestRecord {
    git: Arc<ShellGit>,
    hasher: Arc<dyn CommandConsole>,
    passed: Mutex<Passed>,
    memory: Option<TestMemory>,
}

/// The commands that passed on one state of the files.
#[derive(Debug, Default)]
struct Passed {
    files: Option<Fingerprint>,
    /// How many tests passed, by the arguments of `cargo`.
    runs: BTreeMap<Vec<String>, u64>,
}

/// How the tests of a run ended.
struct Outcome {
    pass: bool,
    /// How many tests passed.
    passed: u64,
    /// Those that failed, when they are few.
    failed: Vec<String>,
}

impl TestRecord {
    /// Tells the files with `git`, under the `shell_git` policy, and with
    /// `hasher`, in Zone C. Records in `memory`, when the project has one.
    #[must_use]
    pub fn new(
        git: &Arc<ShellGit>,
        hasher: &Arc<dyn CommandConsole>,
        memory: Option<TestMemory>,
    ) -> Self {
        Self {
            git: Arc::clone(git),
            hasher: Arc::clone(hasher),
            passed: Mutex::default(),
            memory,
        }
    }

    /// The files as they are now, or `None` when they can't be told.
    #[must_use]
    pub fn files(&self) -> Option<Fingerprint> {
        Snapshot::of(&self.git, self.hasher.as_ref()).fingerprint
    }

    /// How many tests passed when this agent last ran `cargo` with `args`, if
    /// all did and the files were as `now`.
    #[must_use]
    pub fn passed(&self, args: &[String], now: Fingerprint) -> Option<u64> {
        let passed = self.lock();
        if passed.files != Some(now) {
            return None;
        }
        passed.runs.get(args).copied()
    }

    /// Takes the `run` of `cargo` with `args`, which started with the files
    /// as `before`. A run that tested nothing, didn't end, or during which
    /// the files changed says nothing of them and is left out.
    pub fn ran(&self, args: &[String], before: Option<Fingerprint>, run: &ConsoleRun) {
        let Some((before, outcome)) = before.zip(outcome(run)) else {
            return;
        };
        if self.files() != Some(before) {
            return;
        }
        if outcome.pass {
            let mut passed = self.lock();
            if passed.files != Some(before) {
                *passed = Passed {
                    files: Some(before),
                    runs: BTreeMap::new(),
                };
            }
            passed.runs.insert(args.to_vec(), outcome.passed);
        }
        if let Some(memory) = &self.memory {
            memory.observe(args, before, &outcome);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Passed> {
        self.passed.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The project's memory, as an agent's test runs write to it.
#[derive(Debug)]
pub struct TestMemory {
    pub memory: Arc<ProjectMemory>,
    /// Tells what the agent changed.
    pub work: Box<dyn WorkSource>,
}

impl TestMemory {
    /// Records that `cargo` with `args` had `outcome` on `files`. When a test
    /// that used to pass failed, that becomes a note.
    fn observe(&self, args: &[String], files: Fingerprint, outcome: &Outcome) {
        let failed = &outcome.failed;
        let seen = Observed {
            key: command_key(args),
            pass: outcome.pass,
            tree: files.to_string(),
            failed: failed.iter().map(|test| test_key(test)).collect(),
        };
        let surprise = self.memory.with(|memory| {
            let bits = |test: &String| memory.surprise_of_failure(&seen.key, &test_key(test));
            let bits: Vec<f64> = failed.iter().map(bits).collect();
            Ok((memory.observe(now_ms(), seen)?, bits))
        });
        if let Some((seq, bits)) = surprise {
            self.note(seq, failed, &bits);
        }
    }

    /// Writes down which tests failed with the agent's change, when `bits` says
    /// that it is a surprise.
    fn note(&self, seq: u64, failed: &[String], bits: &[f64]) {
        let of_each = failed.iter().zip(bits);
        let broken: Vec<(&String, &f64)> =
            of_each.filter(|(_, bits)| is_promotable(**bits)).collect();
        // The note is as strong as its least surprising test.
        let Some(least) = broken.iter().map(|(_, bits)| **bits).reduce(f64::min) else {
            return;
        };
        let work = match self.work.work() {
            Ok(work) => work,
            Err(why) => return say(&format!("a broken test is not in the memory: {why}")),
        };
        let evidence = Evidence {
            seq,
            millibits: millibits(least),
        };
        let broken: Vec<String> = broken.into_iter().map(|(test, _)| test.clone()).collect();
        let Some(note) = broke(&work, &broken, evidence) else {
            return;
        };
        self.memory.with(|memory| {
            let known = |old: &StoredNote| {
                let old = &old.frontmatter;
                old.title == note.title && old.anchors == note.anchors
            };
            if memory.notes().any(known) {
                return Ok(());
            }
            // Its tests were just found in the accepted code, and the daemon
            // saw it, so nothing else is asked (§5).
            let id = memory.add(now_ms(), note)?;
            memory.promote(now_ms(), &id)
        });
    }
}

/// The hash of a test's name, as the log has it.
fn test_key(name: &str) -> String {
    command_key(&[name.to_owned()])
}

/// How the tests of `run` ended. `None` when none ran to the end.
fn outcome(run: &ConsoleRun) -> Option<Outcome> {
    let code = run.exit_code.filter(|_| !run.timed_out)?;
    let report = compact_test_output(&run.stdout);
    let totals = report.totals?;
    if totals.passed + totals.failed == 0 {
        return None;
    }
    let mut failed = Vec::new();
    // With more, everything broke, which says nothing of any one test.
    if code != EXIT_OK && report.failures.len() <= MAX_FAILED {
        failed = report.failures.into_iter().map(|test| test.name).collect();
    }
    Some(Outcome {
        pass: code == EXIT_OK,
        passed: totals.passed,
        failed,
    })
}

#[cfg(test)]
#[path = "agent_test_record_tests.rs"]
mod tests;
