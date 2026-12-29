//! Records in the project's memory whether the tests an agent ran passed
//! (`docs/memory-design.md` §5). How surprising a result is comes from these.
//!
//! The log gets hashes only: which command, which files, passed or not.

use std::sync::Arc;

use collective::compact::libtest::compact_test_output;
use collective::memory::store::command_key;
use collective::verify::fingerprint::Fingerprint;

use crate::agent_shell_git::ShellGit;
use crate::agent_stats::now_ms;
use crate::agent_verify_steps::Snapshot;
use crate::agent_zone_c::{CommandConsole, ConsoleRun};
use crate::project_memory::ProjectMemory;

/// Exit code of tests that all passed.
const EXIT_OK: i32 = 0;

/// Watches the test runs of one agent.
#[derive(Debug)]
pub struct TestRecord {
    memory: Arc<ProjectMemory>,
    git: Arc<ShellGit>,
    hasher: Arc<dyn CommandConsole>,
}

impl TestRecord {
    /// Records in `memory`. The files are told with `git`, under the
    /// `shell_git` policy, and with `hasher`, in Zone C.
    #[must_use]
    pub fn new(
        memory: Arc<ProjectMemory>,
        git: &Arc<ShellGit>,
        hasher: &Arc<dyn CommandConsole>,
    ) -> Self {
        Self {
            memory,
            git: Arc::clone(git),
            hasher: Arc::clone(hasher),
        }
    }

    /// The files as they are now, or `None` when they can't be told.
    #[must_use]
    pub fn files(&self) -> Option<Fingerprint> {
        Snapshot::of(&self.git, self.hasher.as_ref()).fingerprint
    }

    /// Records the `run` of `cargo` with `args`, which started with the files
    /// as `before`. A run that tested nothing, didn't end, or during which
    /// the files changed says nothing of them and is left out.
    pub fn ran(&self, args: &[String], before: Option<Fingerprint>, run: &ConsoleRun) {
        let Some((before, pass)) = before.zip(outcome(run)) else {
            return;
        };
        if self.files() != Some(before) {
            return;
        }
        self.memory
            .with(|memory| memory.observe(now_ms(), command_key(args), pass, before.to_string()));
    }
}

/// Whether the tests of `run` passed, or `None` when none ran to the end.
fn outcome(run: &ConsoleRun) -> Option<bool> {
    let code = run.exit_code.filter(|_| !run.timed_out)?;
    let totals = compact_test_output(&run.stdout).totals?;
    (totals.passed + totals.failed > 0).then_some(code == EXIT_OK)
}

#[cfg(test)]
#[path = "agent_test_record_tests.rs"]
mod tests;
