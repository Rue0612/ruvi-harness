//! The `verify` tool: the deterministic pre-LLM verification loop of one
//! agent (`docs/verification-design.md`).
//!
//! Every step reuses what already runs elsewhere: `git status` through the
//! `shell_git` policy, the confined parser helper of the cartography, and
//! `cargo fmt --check` / `cargo check` through the `shell_cargo` policy, all
//! in the agent's own Zone C. The loop itself (order, stop rules, report) is
//! [`collective::verify`]. Changed files are hashed and read by small
//! read-only programs in the same Zone C, never by the daemon itself. A
//! report is cached per agent, keyed by the worktree's fingerprint and the
//! turn's mode. The loop runs only when the agent calls the tool, under the
//! same console rules as `shell_cargo`: `cargo check` runs build scripts and
//! proc macros, so nothing starts it on the agent's behalf.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use collective::verify::fingerprint::Fingerprint;
use collective::verify::run_loop;
use ruvi_harness_sandbox::{DEFAULT_CONSOLE_TIMEOUT, ExecutionMode};
use serde_json::{Value, json};

use crate::agent_shell_cargo::{ShellCargo, TurnMode};
use crate::agent_shell_git::ShellGit;
use crate::agent_surgical::FileReader;
use crate::agent_verify_steps::{LoopRunner, Snapshot};
use crate::agent_zone_c::{CommandConsole, CommandSetup, ConsoleRun, ShellAnswer, ZoneCCommand};
use crate::cartography::IndexerSandbox;
use crate::quotas::LeaseKind;

/// Tool name: run the verification loop.
pub const TOOL_VERIFY: &str = "verify";
/// Exit status reported for a passing loop, like a command that succeeded.
const EXIT_PASSED: i32 = 0;
/// Exit status reported when a step failed or could not run.
const EXIT_NOT_PASSED: i32 = 1;
/// Program that hashes changed files in Zone C (`sha256sum -z -- <paths>`).
pub const HASH_PROGRAM: &str = "sha256sum";
/// Program that reads one changed Rust file in Zone C
/// (`head -c <limit> -- <path>`), so an oversized file is never read whole.
pub const READ_PROGRAM: &str = "head";

/// What a cached report is valid for.
type CacheKey = (Fingerprint, ExecutionMode);

/// The last report that may be served again.
#[derive(Debug)]
struct Cached {
    key: CacheKey,
    answer: ShellAnswer,
}

/// Runs one fixed read-only program in the agent's Zone C, with a cleared
/// environment: confined to the worktree, offline, under a console lease.
#[derive(Debug)]
pub struct ZoneCProgram {
    /// The agent's Zone C.
    pub zone: Arc<ZoneCCommand>,
    /// Program name, resolved from the daemon's `PATH`.
    pub program: &'static str,
}

impl CommandConsole for ZoneCProgram {
    fn run(&self, args: &[String]) -> Result<ConsoleRun, String> {
        let setup = CommandSetup {
            program: self.program,
            target_dir: None,
            home: None,
            fixed: &[],
            env: &[],
            timeout: DEFAULT_CONSOLE_TIMEOUT,
            place: LeaseKind::Small,
        };
        self.zone.run(&setup, args)
    }
}

/// The consoles a [`Verifier`] runs through.
#[derive(Debug)]
pub struct VerifyTools {
    /// `git`, under the `shell_git` policy.
    pub git: Arc<ShellGit>,
    /// `cargo`, under the `shell_cargo` policy.
    pub cargo: Arc<ShellCargo>,
    /// [`HASH_PROGRAM`] in Zone C.
    pub hasher: Arc<dyn CommandConsole>,
    /// Reads changed Rust files in Zone C.
    pub reader: Box<dyn FileReader>,
    /// The confined parser helper; without it the syntax step reports itself
    /// unavailable and the rest still runs.
    pub indexer: Option<IndexerSandbox>,
}

/// One agent's verification loop.
#[derive(Debug)]
pub struct Verifier {
    pub(crate) tools: VerifyTools,
    pub(crate) worktree: PathBuf,
    mode: Arc<TurnMode>,
    /// Held for a whole run, so runs never overlap.
    cache: Mutex<Option<Cached>>,
}

impl Verifier {
    /// The loop of the agent in `worktree`, reading the turn's mode from
    /// `mode`.
    #[must_use]
    pub fn new(tools: VerifyTools, worktree: PathBuf, mode: Arc<TurnMode>) -> Self {
        Self {
            tools,
            worktree,
            mode,
            cache: Mutex::new(None),
        }
    }

    /// Runs the loop for the current turn's mode, or serves the cached
    /// report when the worktree has not changed since it was made.
    #[must_use]
    pub fn run(&self) -> ShellAnswer {
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        let mode = self.mode.get();
        let snapshot = Snapshot::take(self);
        let key = snapshot.fingerprint.map(|print| (print, mode));
        if let (Some(key), Some(cached)) = (key, cache.as_ref())
            && cached.key == key
        {
            return cached.answer.clone();
        }
        let mut runner = LoopRunner::new(self, snapshot);
        let report = run_loop(&mut runner, mode == ExecutionMode::Plan);
        let answer = ShellAnswer {
            compact: report.render(false),
            full: runner.into_full_text(),
            exit_code: Some(if report.passed() {
                EXIT_PASSED
            } else {
                EXIT_NOT_PASSED
            }),
        };
        // Cache only a complete report of a worktree that did not change
        // while the loop ran.
        let unchanged = key.is_some_and(|key| Snapshot::take(self).fingerprint == Some(key.0));
        if let Some(key) = key.filter(|_| unchanged && report.is_complete()) {
            *cache = Some(Cached {
                key,
                answer: ShellAnswer {
                    compact: report.render(true),
                    full: answer.full.clone(),
                    exit_code: answer.exit_code,
                },
            });
        }
        answer
    }
}

/// The tool's `tools/list` entry.
#[must_use]
pub fn definition() -> Value {
    json!({
        "name": TOOL_VERIFY,
        "description": "Check the worktree without spending tokens: parse every changed \
                        Rust file, then cargo fmt --check, then cargo check (not in Plan \
                        mode). Answers with one line per step and a handle for \
                        output_read. A report is reused while nothing changes.",
        "inputSchema": { "type": "object", "properties": {} }
    })
}

#[cfg(test)]
#[path = "agent_verify_tests.rs"]
mod tests;
