use serde_json::{Value, json};

use super::*;

const AGENT: &str = "agent-1";
const TURN: u64 = 4;

fn text(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }] })
}

fn refused(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

fn console(text_body: &str, exit: &Value) -> Value {
    let mut result = text(text_body);
    result["_meta"] = json!({ EXIT_CODE_META: exit });
    result
}

fn record(tool: &str, args: &Value, result: &Value, seen: &mut SeenCalls) -> Option<StatsRecord> {
    call_record(AGENT, TURN, tool, args, result, seen)
}

fn reason(record: Option<StatsRecord>) -> Option<WastedReason> {
    match record? {
        StatsRecord::Wasted { reason, .. } => Some(reason),
        _ => None,
    }
}

/// A refusal is a denied call; a command that never started is a failed
/// one, told apart by the fixed marker every start failure carries.
#[test]
fn refusals_are_denied_and_start_failures_failed() {
    let mut seen = SeenCalls::default();
    let args = json!({ "args": ["push"] });
    let denied = record(
        TOOL_SHELL_GIT,
        &args,
        &refused("git push is not available"),
        &mut seen,
    );
    assert_eq!(reason(denied), Some(WastedReason::Denied));
    let line = format!("git{NOT_STARTED}no console lease");
    let failed = record(TOOL_SHELL_GIT, &args, &refused(&line), &mut seen);
    assert_eq!(reason(failed), Some(WastedReason::Failed));
}

/// A console command with no exit status (signal or time limit) gave no
/// result and is failed. A cargo run that finished with failures is its own
/// category, apart from wasted calls. A fatal git error (128) is failed; git's
/// status 1 is an answer, such as `git grep` finding nothing.
#[test]
fn console_results_by_exit_status() {
    let mut seen = SeenCalls::default();
    let args = json!({ "args": ["test"] });
    let killed = record(
        TOOL_SHELL_CARGO,
        &args,
        &console("stopped", &Value::Null),
        &mut seen,
    );
    assert_eq!(reason(killed), Some(WastedReason::Failed));
    let red = record(
        TOOL_SHELL_CARGO,
        &args,
        &console("1 failed", &json!(101)),
        &mut seen,
    );
    assert!(
        matches!(red, Some(StatsRecord::FailedTest { ref tool, .. }) if tool == TOOL_SHELL_CARGO),
        "{red:?}"
    );
    let green = record(
        TOOL_SHELL_CARGO,
        &args,
        &console("ok", &json!(0)),
        &mut seen,
    );
    assert_eq!(green, None);
    let fatal = record(
        TOOL_SHELL_GIT,
        &json!({ "args": ["show", "nope"] }),
        &console("bad revision", &json!(128)),
        &mut seen,
    );
    assert_eq!(reason(fatal), Some(WastedReason::Failed));
    let no_match = record(
        TOOL_SHELL_GIT,
        &json!({ "args": ["grep", "absent"] }),
        &console("", &json!(1)),
        &mut seen,
    );
    assert_eq!(no_match, None);
}

/// A `shell` command that failed gave an answer, whatever its status; one
/// that was stopped gave none.
#[test]
fn only_a_stopped_shell_command_is_failed() {
    let mut seen = SeenCalls::default();
    let args = json!({ "command": "exit 128" });
    for code in [1, 128] {
        let result = console(&format!("status {code}"), &json!(code));
        assert_eq!(record(TOOL_SHELL, &args, &result, &mut seen), None);
    }
    let stopped = console("stopped", &Value::Null);
    let stopped = record(TOOL_SHELL, &args, &stopped, &mut seen);
    assert_eq!(reason(stopped), Some(WastedReason::Failed));
}

/// The same tool, arguments and result again is a repeat, even though each
/// answer names a new `output_read` handle; the repeat carries the two
/// hashes. A new result is not a repeat.
#[test]
fn the_same_call_and_result_again_is_repeated() {
    let mut seen = SeenCalls::default();
    let args = json!({ "args": ["status"] });
    let first = console(
        "M a.rs\ngit exited with status 0\nfull output: output_read out-1",
        &json!(0),
    );
    let again = console(
        "M a.rs\ngit exited with status 0\nfull output: output_read out-2",
        &json!(0),
    );
    assert_eq!(record(TOOL_SHELL_GIT, &args, &first, &mut seen), None);
    let repeat = record(TOOL_SHELL_GIT, &args, &again, &mut seen);
    match repeat {
        Some(StatsRecord::Wasted {
            reason: WastedReason::Repeated,
            args_sha256: Some(args_hash),
            result_sha256: Some(result_hash),
            ..
        }) => assert_eq!((args_hash.len(), result_hash.len()), (64, 64)),
        other => panic!("{other:?}"),
    }
    let changed = console("M b.rs\ngit exited with status 0", &json!(0));
    assert_eq!(record(TOOL_SHELL_GIT, &args, &changed, &mut seen), None);
    assert_eq!(
        record(
            "output_read",
            &json!({ "handle": "out-1" }),
            &text("x"),
            &mut seen
        ),
        None
    );
}

/// Repeat memory is bounded: once full it stops remembering, so a call it
/// could not keep is never reported as a repeat.
#[test]
fn repeat_memory_is_bounded() {
    let mut seen = SeenCalls::default();
    for n in 0..MAX_REMEMBERED_CALLS {
        record(
            "output_read",
            &json!({ "handle": n }),
            &text("x"),
            &mut seen,
        );
    }
    let late = json!({ "handle": "late" });
    assert_eq!(record("output_read", &late, &text("x"), &mut seen), None);
    assert_eq!(record("output_read", &late, &text("x"), &mut seen), None);
}
