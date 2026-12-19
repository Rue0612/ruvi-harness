//! The `verify` tool: the deterministic pre-LLM verification loop of one
//! agent (`docs/verification-design.md`).
//!
//! Every step reuses what already runs elsewhere: `git status` through the
//! `shell_git` policy, the confined parser helper of the cartography, and
//! `cargo fmt --check` / `cargo check` through the `shell_cargo` policy, all
//! in the agent's own Zone C. The loop itself (order, stop rules, report) is
//! [`collective::verify`]. A report is cached per agent, keyed by the
//! worktree's fingerprint and the turn's mode, and a run starts in the
//! background after each Build turn.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use collective::verify::fingerprint::Fingerprint;
use collective::verify::run_loop;
use ruvi_harness_sandbox::ExecutionMode;
use serde_json::{Value, json};

use crate::agent_shell_cargo::{ShellCargo, TurnMode};
use crate::agent_shell_git::ShellGit;
use crate::agent_verify_steps::{LoopRunner, Snapshot};
use crate::agent_zone_c::ShellAnswer;
use crate::cartography::IndexerSandbox;

/// Tool name: run the verification loop.
pub const TOOL_VERIFY: &str = "verify";
/// Exit status reported for a passing loop, like a command that succeeded.
const EXIT_PASSED: i32 = 0;
/// Exit status reported when a step failed or could not run.
const EXIT_NOT_PASSED: i32 = 1;
/// Name of the background thread.
const BACKGROUND_THREAD_NAME: &str = "verify";

/// What a cached report is valid for.
type CacheKey = (Fingerprint, ExecutionMode);

/// The last report that may be served again.
#[derive(Debug)]
struct Cached {
    key: CacheKey,
    answer: ShellAnswer,
}

/// One agent's verification loop.
#[derive(Debug)]
pub struct Verifier {
    pub(crate) git: Arc<ShellGit>,
    pub(crate) cargo: Arc<ShellCargo>,
    pub(crate) indexer: Option<IndexerSandbox>,
    pub(crate) worktree: PathBuf,
    mode: Arc<TurnMode>,
    /// Held for a whole run, so runs never overlap.
    cache: Mutex<Option<Cached>>,
    /// A background run is queued or running.
    background: AtomicBool,
}

impl Verifier {
    /// The loop of the agent in `worktree`. Without `indexer` the syntax
    /// step reports itself unavailable and the rest still runs.
    #[must_use]
    pub fn new(
        git: Arc<ShellGit>,
        cargo: Arc<ShellCargo>,
        indexer: Option<IndexerSandbox>,
        worktree: PathBuf,
        mode: Arc<TurnMode>,
    ) -> Self {
        Self {
            git,
            cargo,
            indexer,
            worktree,
            mode,
            cache: Mutex::new(None),
            background: AtomicBool::new(false),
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

    /// Starts a run on a background thread, unless one is already queued
    /// or running; its report lands in the cache.
    pub fn spawn_background(self: &Arc<Self>) {
        if self.background.swap(true, Ordering::AcqRel) {
            return;
        }
        let verifier = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name(BACKGROUND_THREAD_NAME.to_owned())
            .spawn(move || {
                let _ = verifier.run();
                verifier.background.store(false, Ordering::Release);
            });
        if spawned.is_err() {
            self.background.store(false, Ordering::Release);
        }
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
