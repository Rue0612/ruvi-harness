//! Tests for `shell_git`: the shim's safety arguments reach git, commands
//! either policy refuses never run, and long output is cut with a count.

use std::sync::{Arc, Mutex};

use ruvi_harness_sandbox::ExecutionMode;
use ruvi_harness_sandbox::git_shim::{
    DENY_GLOBAL_OPTION, DENY_MUTATING, DENY_UNSAFE_ARG, GIT_SHIM_SAFETY_ARGS,
};
use serde_json::json;

use std::fmt::Write as _;

use super::*;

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
    tool: ShellGit,
    runs: Arc<Mutex<Vec<Vec<String>>>>,
    mode: Arc<TurnMode>,
}

fn fixture(stdout: &str) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let runs = Arc::default();
    let mode = Arc::new(TurnMode::default());
    let console = FakeConsole {
        runs: Arc::clone(&runs),
        answer: ConsoleRun {
            exit_code: Some(0),
            stdout: stdout.to_owned(),
            stderr: String::new(),
            timed_out: false,
            ..ConsoleRun::default()
        },
    };
    let tool = ShellGit::new(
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

/// git runs with the shim's safety arguments first and the agent's own
/// arguments after them, so `fsmonitor`, hooks, external diff and the pager
/// are off before git reads anything.
#[test]
fn the_safety_arguments_reach_git() {
    let fx = fixture(" M src/lib.rs\n");
    let answer = fx.tool.execute(&json!({ "args": ["status", "--short"] }));
    let answer = answer.unwrap();
    assert_eq!(answer.compact, " M src/lib.rs\ngit exited with status 0");
    assert_eq!(answer.full, " M src/lib.rs\n");
    let runs = fx.runs.lock().unwrap();
    let args = &runs[0];
    assert_eq!(&args[..GIT_SHIM_SAFETY_ARGS.len()], GIT_SHIM_SAFETY_ARGS);
    assert_eq!(&args[GIT_SHIM_SAFETY_ARGS.len()..], ["status", "--short"]);
}

/// Reading git is allowed in Plan mode too: it changes nothing.
#[test]
fn plan_mode_reads_git() {
    let fx = fixture("abc123\n");
    fx.mode.set(ExecutionMode::Plan);
    assert!(fx.tool.execute(&json!({ "args": ["log", "-1"] })).is_ok());
    fx.mode.set(ExecutionMode::Build);
    assert!(
        fx.tool
            .execute(&json!({ "args": ["blame", "a.rs"] }))
            .is_ok()
    );
    assert_eq!(fx.runs.lock().unwrap().len(), 2);
}

/// Mutating subcommands, global options and options that run programs get
/// the shim's fixed line and never reach the console.
#[test]
fn refused_commands_never_run() {
    let fx = fixture("");
    let cases = [
        (json!({ "args": ["commit", "-m", "x"] }), DENY_MUTATING),
        (json!({ "args": ["-C", "/", "status"] }), DENY_GLOBAL_OPTION),
        (json!({ "args": ["diff", "--ext-diff"] }), DENY_UNSAFE_ARG),
    ];
    for (arguments, line) in cases {
        assert_eq!(fx.tool.execute(&arguments).unwrap_err(), line);
    }
    assert!(fx.runs.lock().unwrap().is_empty());
}

/// Arguments that are not an array of strings are refused with a line that
/// names the tool, without running anything.
#[test]
fn malformed_arguments_are_refused() {
    let fx = fixture("");
    for arguments in [
        json!({}),
        json!({ "args": "status" }),
        json!({ "args": [1] }),
    ] {
        let line = fx.tool.execute(&arguments).unwrap_err();
        assert!(line.starts_with(TOOL_SHELL_GIT), "{line}");
    }
    assert!(fx.runs.lock().unwrap().is_empty());
}

/// Long output is cut to [`MAX_GIT_LINES`] with a count of what was left
/// out; the full text stays whole for `output_read`.
#[test]
fn long_output_is_cut_with_a_count() {
    let text = (0..MAX_GIT_LINES + 5).fold(String::new(), |mut text, n| {
        let _ = writeln!(text, "line {n}");
        text
    });
    let fx = fixture(&text);
    let answer = fx.tool.execute(&json!({ "args": ["log"] })).unwrap();
    let lines: Vec<&str> = answer.compact.lines().collect();
    assert_eq!(lines.len(), MAX_GIT_LINES + 2);
    assert_eq!(lines[MAX_GIT_LINES], "[5 more lines in the full output]");
    assert_eq!(answer.full, text);
}
