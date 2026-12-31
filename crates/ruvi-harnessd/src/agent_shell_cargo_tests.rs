//! Tests for `shell_cargo`: both policies must allow a command before the
//! console runs it, and the agent reads a compact answer.

use std::sync::{Arc, Mutex};

use ruvi_harness_sandbox::cargo_shim::{CARGO_SHIM_JSON_ARG, CARGO_SHIM_OFFLINE_ARG, DENY_NETWORK};
use serde_json::json;

use super::*;
use crate::agent_zone_c::{CommandConsole, ConsoleRun};

/// A console that records each run and answers with a canned result.
#[derive(Debug, Default)]
struct FakeConsole {
    runs: Arc<Mutex<Vec<Vec<String>>>>,
    answer: ConsoleRun,
}

impl CommandConsole for FakeConsole {
    fn run(&self, args: &[String]) -> Result<ConsoleRun, String> {
        self.runs.lock().unwrap().push(args.to_vec());
        Ok(self.answer.clone())
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    tool: ShellCargo,
    runs: Arc<Mutex<Vec<Vec<String>>>>,
    mode: Arc<TurnMode>,
}

fn fixture(answer: ConsoleRun) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let runs = Arc::default();
    let mode = Arc::new(TurnMode::default());
    let console = FakeConsole {
        runs: Arc::clone(&runs),
        answer,
    };
    let tool = ShellCargo::new(
        Box::new(console),
        dir.path().to_path_buf(),
        Arc::clone(&mode),
    );
    Fixture {
        _dir: dir,
        tool,
        runs,
        mode,
    }
}

fn ok_run(stdout: &str, stderr: &str) -> ConsoleRun {
    ConsoleRun {
        exit_code: Some(0),
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
        timed_out: false,
        ..ConsoleRun::default()
    }
}

/// In a Build turn the shim's exact arguments reach the console, and the
/// full output keeps both streams for `output_read`.
#[test]
fn build_turn_runs_the_shim_arguments() {
    let fx = fixture(ok_run("", "Checking collective\n"));
    fx.mode.set(ExecutionMode::Build);
    let answer = fx
        .tool
        .execute(&json!({ "args": ["check", "-p", "collective"] }))
        .unwrap();
    assert_eq!(
        *fx.runs.lock().unwrap(),
        [vec![
            "check".to_owned(),
            CARGO_SHIM_OFFLINE_ARG.to_owned(),
            CARGO_SHIM_JSON_ARG.to_owned(),
            "-p".to_owned(),
            "collective".to_owned(),
        ]]
    );
    assert!(
        answer.compact.ends_with("cargo exited with status 0"),
        "{}",
        answer.compact
    );
    assert_eq!(answer.full, "Checking collective\n");
}

/// A turn starts in Plan mode until the supervisor sets it, and Plan mode
/// never builds; `fmt --check` only reads, so it still runs.
#[test]
fn plan_turn_refuses_builds_but_checks_formatting() {
    let fx = fixture(ok_run("", ""));
    assert_eq!(
        fx.tool.execute(&json!({ "args": ["check"] })),
        Err(DENY_BROKER.to_owned())
    );
    assert!(fx.runs.lock().unwrap().is_empty(), "nothing ran");
    assert!(
        fx.tool
            .execute(&json!({ "args": ["fmt", "--check"] }))
            .is_ok()
    );
    assert_eq!(fx.runs.lock().unwrap().len(), 1);
}

/// A command the shim refuses never reaches the console, whatever the mode.
#[test]
fn shim_refusal_runs_nothing() {
    let fx = fixture(ok_run("", ""));
    fx.mode.set(ExecutionMode::Build);
    assert_eq!(
        fx.tool.execute(&json!({ "args": ["install", "ripgrep"] })),
        Err(DENY_NETWORK.to_owned())
    );
    assert!(fx.runs.lock().unwrap().is_empty());
}

/// Arguments must be an array of strings; anything else is refused before
/// classification.
#[test]
fn malformed_arguments_are_refused() {
    let fx = fixture(ok_run("", ""));
    for arguments in [
        json!({}),
        json!({ "args": "check" }),
        json!({ "args": ["check", 1] }),
    ] {
        assert!(fx.tool.execute(&arguments).is_err(), "{arguments}");
    }
}

/// Test output is compacted as libtest text, and a run stopped at its time
/// limit says so instead of a status code.
#[test]
fn test_output_is_compacted_and_timeouts_are_named() {
    let libtest = "running 1 test\ntest a ... ok\n\ntest result: ok. 1 passed; 0 failed; \
                   0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
    let fx = fixture(ConsoleRun {
        exit_code: None,
        stdout: libtest.to_owned(),
        stderr: String::new(),
        timed_out: true,
        ..ConsoleRun::default()
    });
    fx.mode.set(ExecutionMode::Build);
    let answer = fx.tool.execute(&json!({ "args": ["test"] })).unwrap();
    assert!(answer.compact.contains("1 passed"), "{}", answer.compact);
    assert!(
        answer
            .compact
            .ends_with("cargo was stopped at its time limit")
    );
    assert!(answer.compact.len() < libtest.len());
}

/// Cargo writes why it built nothing only to stderr, so the summary carries
/// it, and says who can download a missing crate.
#[test]
fn a_run_without_a_result_says_why() {
    let missing = "error: failed to download `itoa v1.0.19`\n\nCaused by:\n  attempting to make \
                   an HTTP request, but --offline was specified\n";
    let broken = "   Compiling x v0.1.0\nerror[E0308]: mismatched types\n --> src/lib.rs:1:25\n\
                  error: could not compile `x` (lib) due to 1 previous error\n";
    let told = |command: &str, stderr: &str| {
        let fx = fixture(ConsoleRun {
            exit_code: Some(101),
            stderr: stderr.to_owned(),
            ..ConsoleRun::default()
        });
        fx.mode.set(ExecutionMode::Build);
        let answer = fx.tool.execute(&json!({ "args": [command] })).unwrap();
        answer.compact
    };
    for command in ["check", "test"] {
        let text = told(command, missing);
        assert!(text.contains("failed to download `itoa v1.0.19`"), "{text}");
        assert!(text.contains(MISSING_CRATE), "{text}");
        let text = told(command, broken);
        assert!(text.contains("error[E0308]: mismatched types"), "{text}");
        assert!(!text.contains("Compiling"), "{text}");
        assert!(!text.contains(MISSING_CRATE), "{text}");
    }
}

/// Only the start of a very long output is kept, so what comes last is not
/// known.
#[test]
fn a_cut_error_tells_no_missing_crate() {
    let missing = "note: offline mode (via `--offline`) can\n";
    let ran = |stderr: String| ConsoleRun {
        exit_code: Some(101),
        stderr,
        ..ConsoleRun::default()
    };
    assert!(stopped_without_crate(&ran(missing.to_owned())));
    let filled = missing.to_owned() + &"x".repeat(MAX_ZONE_C_OUTPUT_BYTES - missing.len());
    assert!(!stopped_without_crate(&ran(filled)));
}
