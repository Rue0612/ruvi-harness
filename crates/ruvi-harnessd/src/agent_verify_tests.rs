//! Tests for `verify`: the loop runs through the agent's own git and cargo
//! policies, reports one line per step, and reuses a report only while the
//! worktree's fingerprint and the turn's mode stay the same.

use std::fs;
use std::sync::{Arc, Mutex};

use ruvi_harness_sandbox::ExecutionMode;

use super::*;
use crate::agent_shell_cargo::{ShellCargo, TurnMode};
use crate::agent_shell_git::ShellGit;
use crate::agent_zone_c::{CommandConsole, ConsoleRun};

const OID: &str = "0123456789abcdef0123456789abcdef01234567";
const CHECK_OK: &str = "{\"reason\":\"build-finished\",\"success\":true}\n";

/// A console that records each run and answers by the first argument that
/// names a git or cargo subcommand.
#[derive(Debug)]
struct Scripted {
    runs: Arc<Mutex<Vec<Vec<String>>>>,
    answers: Arc<Mutex<Vec<(&'static str, ConsoleRun)>>>,
}

impl CommandConsole for Scripted {
    fn run(&self, args: &[String]) -> Result<ConsoleRun, String> {
        self.runs.lock().unwrap().push(args.to_vec());
        let answers = self.answers.lock().unwrap();
        answers
            .iter()
            .find(|(subcommand, _)| args.iter().any(|arg| arg == subcommand))
            .map(|(_, run)| run.clone())
            .ok_or_else(|| "no scripted answer".to_owned())
    }
}

fn run(code: i32, stdout: &str) -> ConsoleRun {
    ConsoleRun {
        exit_code: Some(code),
        stdout: stdout.to_owned(),
        ..ConsoleRun::default()
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    verifier: Verifier,
    mode: Arc<TurnMode>,
    runs: Arc<Mutex<Vec<Vec<String>>>>,
    answers: Arc<Mutex<Vec<(&'static str, ConsoleRun)>>>,
}

impl Fixture {
    /// A worktree where `Cargo.toml` changed, git and cargo succeeding, in
    /// a Build turn.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();
        let runs = Arc::default();
        let answers = Arc::new(Mutex::new(vec![
            (
                "status",
                run(0, &format!("# branch.oid {OID}\0? Cargo.toml\0")),
            ),
            ("fmt", run(0, "")),
            ("check", run(0, CHECK_OK)),
        ]));
        let mode = Arc::new(TurnMode::default());
        mode.set(ExecutionMode::Build);
        let console = || Scripted {
            runs: Arc::clone(&runs),
            answers: Arc::clone(&answers),
        };
        let worktree = dir.path().to_path_buf();
        let git = ShellGit::new(Box::new(console()), worktree.clone(), Arc::clone(&mode));
        let cargo = ShellCargo::new(Box::new(console()), worktree.clone(), Arc::clone(&mode));
        let verifier = Verifier::new(
            Arc::new(git),
            Arc::new(cargo),
            None,
            worktree,
            Arc::clone(&mode),
        );
        Self {
            dir,
            verifier,
            mode,
            runs,
            answers,
        }
    }

    fn answer(&self, subcommand: &'static str, answer: ConsoleRun) {
        let mut answers = self.answers.lock().unwrap();
        answers.retain(|(name, _)| *name != subcommand);
        answers.push((subcommand, answer));
    }

    /// Cargo runs so far (git runs are not counted).
    fn cargo_runs(&self) -> usize {
        let runs = self.runs.lock().unwrap();
        runs.iter()
            .filter(|args| args[0] == "fmt" || args[0] == "check")
            .count()
    }
}

/// With every step passing, the report says so step by step, and both cargo
/// steps ran with the shim's arguments.
#[test]
fn passing_worktree_reports_each_step() {
    let fx = Fixture::new();
    let answer = fx.verifier.run();
    assert_eq!(
        answer.compact,
        "verify: passed\n\
         changes: passed, 1 changed paths, 0 Rust files\n\
         syntax: skipped (no changed Rust file)\n\
         format: passed\n\
         check: passed, cargo: ok, 0 errors, 0 warnings"
    );
    let runs = fx.runs.lock().unwrap();
    assert!(runs.iter().any(|args| args[..2] == ["check", "--offline"]));
    assert!(
        runs.iter()
            .any(|args| args[..] == ["fmt", "--all", "--check"])
    );
}

/// The same worktree in the same mode is served from the cache, without
/// running cargo again; an edit makes the loop run again.
#[test]
fn cache_follows_the_fingerprint() {
    let fx = Fixture::new();
    let _ = fx.verifier.run();
    assert_eq!(fx.cargo_runs(), 2);
    let again = fx.verifier.run();
    assert!(again.compact.starts_with("verify: passed (cached)\n"));
    assert_eq!(fx.cargo_runs(), 2);
    fs::write(
        fx.dir.path().join("Cargo.toml"),
        "[package]\nname = \"x\"\n",
    )
    .unwrap();
    let edited = fx.verifier.run();
    assert!(edited.compact.starts_with("verify: passed\n"));
    assert_eq!(fx.cargo_runs(), 4);
}

/// Plan mode never builds: check is skipped, and a Plan report is not
/// served to a Build turn.
#[test]
fn plan_mode_skips_check_and_has_its_own_cache_entry() {
    let fx = Fixture::new();
    fx.mode.set(ExecutionMode::Plan);
    let plan = fx.verifier.run();
    assert!(
        plan.compact
            .ends_with("check: skipped (Plan mode does not build)")
    );
    fx.mode.set(ExecutionMode::Build);
    let build = fx.verifier.run();
    assert!(
        build
            .compact
            .ends_with("check: passed, cargo: ok, 0 errors, 0 warnings")
    );
}

/// A formatter diff names the files, relative to the worktree, and check
/// still runs.
#[test]
fn format_failure_names_files_and_still_checks() {
    let fx = Fixture::new();
    let root = fx.dir.path().display();
    let diff = format!("Diff in {root}/src/lib.rs:3:\n-a\n+b\nDiff in {root}/src/lib.rs:9:\n");
    fx.answer("fmt", run(1, &diff));
    let answer = fx.verifier.run();
    assert!(
        answer
            .compact
            .contains("format: failed, 1 files need cargo fmt\n  src/lib.rs\n")
    );
    assert!(
        answer
            .compact
            .ends_with("check: passed, cargo: ok, 0 errors, 0 warnings")
    );
    assert!(answer.full.contains("Diff in"));
}

/// When git cannot list the changes, the loop stops there and runs no cargo.
#[test]
fn git_failure_stops_the_loop() {
    let fx = Fixture::new();
    fx.answer("status", run(128, ""));
    let answer = fx.verifier.run();
    assert!(answer.compact.starts_with("verify: failed at changes\n"));
    assert_eq!(fx.cargo_runs(), 0);
}

/// A changed Rust file with no parser helper makes the syntax step
/// unavailable; such an incomplete report is never cached.
#[test]
fn missing_parser_is_reported_and_not_cached() {
    let fx = Fixture::new();
    fs::write(fx.dir.path().join("lib.rs"), "fn main() {}\n").unwrap();
    fx.answer("status", run(0, &format!("# branch.oid {OID}\0? lib.rs\0")));
    let first = fx.verifier.run();
    assert!(
        first
            .compact
            .starts_with("verify: incomplete (syntax unavailable)\n")
    );
    let second = fx.verifier.run();
    assert!(!second.compact.contains("(cached)"));
}
