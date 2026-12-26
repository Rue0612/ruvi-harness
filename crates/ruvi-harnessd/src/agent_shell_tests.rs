//! Tests for `shell`: nothing runs without a yes, in Plan mode or when the
//! question cannot show the whole command, and long output keeps both ends.

use std::fmt::Write as _;
use std::sync::Mutex;
use std::thread;

use collective::mcp::McpHandler;
use collective::store::CollectiveStore;

use super::*;
use crate::agent_mcp_service::{AgentCapsuleTools, AgentToolService, McpCaller};

/// A console that records each run and answers with a canned result.
#[derive(Debug, Default)]
struct FakeConsole {
    runs: Arc<Mutex<Vec<Vec<String>>>>,
    stdout: String,
}

impl CommandConsole for FakeConsole {
    fn run(&self, args: &[String]) -> Result<ConsoleRun, String> {
        self.runs.lock().unwrap().push(args.to_vec());
        Ok(ConsoleRun {
            exit_code: Some(0),
            stdout: self.stdout.clone(),
            stderr: format!("{REPORT_PREFIX} landlock abi 8\n"),
            timed_out: false,
        })
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    tool: Shell,
    runs: Arc<Mutex<Vec<Vec<String>>>>,
    mode: Arc<TurnMode>,
    asks: Arc<TurnAsks>,
}

fn fixture(stdout: &str) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let runs = Arc::default();
    let (mode, asks) = (Arc::new(TurnMode::default()), Arc::new(TurnAsks::default()));
    mode.set(ExecutionMode::Build);
    let console = FakeConsole {
        runs: Arc::clone(&runs),
        stdout: stdout.to_owned(),
    };
    let tool = Shell::new(
        Box::new(console),
        dir.path().to_path_buf(),
        Arc::clone(&mode),
        Arc::clone(&asks),
    );
    Fixture {
        dir,
        tool,
        runs,
        mode,
        asks,
    }
}

impl Fixture {
    /// Calls the tool in a turn whose user gives `decision`; returns the
    /// answer and what the user was asked.
    fn call(
        &self,
        command: &str,
        decision: PermissionDecision,
    ) -> (Result<ShellAnswer, String>, Vec<PermissionRequest>) {
        let (open, incoming) = self.asks.open();
        thread::scope(|scope| {
            let user = scope.spawn(move || {
                let mut asked = Vec::new();
                incoming.answer_with(
                    |request| {
                        asked.push(request.clone());
                        decision
                    },
                    |_| None,
                );
                asked
            });
            let answer = self.tool.execute(&json!({ "command": command }));
            drop(open);
            (answer, user.join().unwrap())
        })
    }

    fn runs(&self) -> Vec<Vec<String>> {
        self.runs.lock().unwrap().clone()
    }
}

/// The user sees the exact command, the agent doesn't see the sandbox's own
/// report, and after a yes bash gets it unchanged.
#[test]
fn an_allowed_command_runs_as_shown() {
    let fx = fixture("hi\n");
    let command = "cd src && ls | wc -l\necho \"ção\"";
    let (answer, asked) = fx.call(command, PermissionDecision::Allow);
    assert_eq!(answer.unwrap().compact, "hi\nshell exited with status 0");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].tool, TOOL_SHELL);
    assert_eq!(asked[0].input, json!({ "command": command }));
    assert_eq!(fx.runs(), [["-c", command]]);
}

/// A no, and no turn to ask in, both leave the command unrun.
#[test]
fn nothing_runs_without_a_yes() {
    let fx = fixture("");
    let (answer, asked) = fx.call("ls", PermissionDecision::Deny);
    assert_eq!(answer.unwrap_err(), DENY_USER);
    assert_eq!(asked.len(), 1);
    let between_turns = fx.tool.execute(&json!({ "command": "ls" }));
    assert_eq!(between_turns.unwrap_err(), DENY_USER);
    assert_eq!(fx.runs().len(), 0);
}

/// Plan mode refuses without asking, so a yes cannot unlock it.
#[test]
fn plan_mode_refuses_without_asking() {
    let fx = fixture("");
    fx.mode.set(ExecutionMode::Plan);
    let (answer, asked) = fx.call("ls", PermissionDecision::Allow);
    assert_eq!(answer.unwrap_err(), DENY_PLAN);
    assert_eq!(asked.len(), 0);
    assert_eq!(fx.runs().len(), 0);
}

/// A command the question could not show in full, or that holds characters
/// the user would not see, is refused before anyone is asked.
#[test]
fn a_command_the_user_could_not_read_is_refused() {
    let fx = fixture("");
    let longest = "x".repeat(INPUT_LIMIT - json!({ "command": "" }).to_string().len());
    assert_eq!(fx.call(&longest, PermissionDecision::Deny).1.len(), 1);
    let cases = [
        (format!("{longest}x"), DENY_TOO_LONG),
        // Each quote takes two characters once it is shown.
        ("\"".repeat(INPUT_LIMIT / 2), DENY_TOO_LONG),
        ("ls \u{202e}txt".to_owned(), DENY_HIDDEN),
        ("ls\u{200b}".to_owned(), DENY_HIDDEN),
        ("ls \u{e0041}".to_owned(), DENY_HIDDEN),
        ("ls\r\u{1b}[2K".to_owned(), DENY_HIDDEN),
    ];
    for (command, line) in cases {
        let (answer, asked) = fx.call(&command, PermissionDecision::Allow);
        assert_eq!(answer.unwrap_err(), line, "{command:?}");
        assert_eq!(asked.len(), 0, "{command:?}");
    }
    assert_eq!(fx.runs().len(), 0);
}

/// Anything but a non-empty string is refused with a line naming the tool.
#[test]
fn malformed_arguments_are_refused() {
    let fx = fixture("");
    for arguments in [
        json!({}),
        json!({ "command": ["ls"] }),
        json!({ "command": " \n" }),
    ] {
        let line = fx.tool.execute(&arguments).unwrap_err();
        assert!(line.starts_with(TOOL_SHELL), "{line}");
    }
}

/// Long output keeps its start and its end, where most programs put the
/// error, with a count of what is between; the full text stays whole.
#[test]
fn long_output_keeps_both_ends() {
    let total = HEAD_LINES + TAIL_LINES;
    let numbered = |count: usize| {
        (0..count).fold(String::new(), |mut text, n| {
            let _ = writeln!(text, "line {n}");
            text
        })
    };
    let whole = fixture(&numbered(total));
    let answer = whole.call("x", PermissionDecision::Allow).0.unwrap();
    assert_eq!(answer.compact.lines().count(), total + 1);

    let text = numbered(total + 5);
    let answer = fixture(&text)
        .call("x", PermissionDecision::Allow)
        .0
        .unwrap();
    let lines: Vec<&str> = answer.compact.lines().collect();
    assert_eq!(lines.len(), total + 2);
    assert_eq!(lines[HEAD_LINES - 1], format!("line {}", HEAD_LINES - 1));
    assert_eq!(lines[HEAD_LINES], "[5 more lines in the full output]");
    assert_eq!(lines[total], format!("line {}", total + 4));
    assert!(answer.full.starts_with(&text));
}

/// Agents see `shell` in the tool list only while a Build turn runs.
#[test]
fn plan_mode_does_not_list_the_tool() {
    let fx = fixture("");
    let handler = McpHandler::new(CollectiveStore::new(fx.dir.path().join("data")));
    let tools = AgentCapsuleTools::new(handler).with_shell(fx.tool);
    let listed = || {
        let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        let answer = tools.handle(&McpCaller::new("a"), &request).unwrap();
        answer["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == TOOL_SHELL)
    };
    assert!(listed());
    fx.mode.set(ExecutionMode::Plan);
    assert!(!listed());
}
