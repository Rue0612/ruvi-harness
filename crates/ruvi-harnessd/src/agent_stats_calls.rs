//! Tool calls the daemon serves itself, in the flight recorder (flight
//! recorder design §3, step 3). Only these carry full arguments and results,
//! so only they can be judged exactly.
//!
//! - **Denied:** the tool refused the call (a fixed refusal line).
//! - **Failed:** a console command never started, was killed by a signal or
//!   stopped at its time limit, so it gave no result; or `git` stopped with
//!   its fatal status 128 (a bad name, a missing branch, an invalid
//!   argument), a command the agent paid for and lost. Its status 1 is an
//!   answer (`git grep` found nothing, `git diff --exit-code` found changes)
//!   and is not counted (Rue, 2026-12-20).
//! - **Failed test:** a `cargo` run finished and reported failures. That is
//!   its own category (Rue, 2026-12-19), not a wasted call, because a failing
//!   test can be useful or wasted.
//! - **Repeated:** the same tool, arguments and result as an earlier call of
//!   the task. Results are compared without their `output_read` handle line,
//!   which differs on every call.
//!
//! Arguments and results are never stored: only their byte counts and, for
//! repeats, their SHA-256.

use std::collections::HashSet;
use std::fmt::Write as _;

use collective::stats::WastedReason;
use collective::stats::log::StatsRecord;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::agent_mcp_service::FULL_OUTPUT_PREFIX;
use crate::agent_shell_cargo::TOOL_SHELL_CARGO;
use crate::agent_shell_git::TOOL_SHELL_GIT;
use crate::agent_zone_c::{EXIT_CODE_META, NOT_STARTED};
use crate::allowed::tool::TOOL_ALLOWED_COMMAND;

/// Calls remembered per agent for repeat detection; past it new calls are
/// not remembered, so the bound never yields a false repeat.
pub const MAX_REMEMBERED_CALLS: usize = 4096;
/// The console tools, whose results carry an exit status.
const CONSOLE_TOOLS: &[&str] = &[TOOL_SHELL_CARGO, TOOL_SHELL_GIT, TOOL_ALLOWED_COMMAND];
/// Exit status of a command that succeeded.
const EXIT_SUCCESS: i64 = 0;
/// Exit status of a fatal git error.
const GIT_FATAL_EXIT: i64 = 128;

/// Calls seen so far: tool, argument hash, result hash.
#[derive(Debug, Default)]
pub struct SeenCalls(HashSet<(String, String, String)>);

/// Where one answered call goes in the log, if anywhere.
#[must_use]
pub fn call_record(
    agent: &str,
    turn: u64,
    tool: &str,
    arguments: &Value,
    result: &Value,
    seen: &mut SeenCalls,
) -> Option<StatsRecord> {
    let arguments_text = arguments.to_string();
    let text = text_of(result);
    let bytes = (arguments_text.len() + text.len()) as u64;
    let wasted = |reason, args_sha256, result_sha256| StatsRecord::Wasted {
        agent: agent.to_owned(),
        turn,
        tool: tool.to_owned(),
        reason,
        bytes,
        args_sha256,
        result_sha256,
    };
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        let reason = if text.contains(NOT_STARTED) {
            WastedReason::Failed
        } else {
            WastedReason::Denied
        };
        return Some(wasted(reason, None, None));
    }
    if CONSOLE_TOOLS.contains(&tool) {
        match exit_code(result) {
            Some(Value::Null) => return Some(wasted(WastedReason::Failed, None, None)),
            Some(code) if tool == TOOL_SHELL_GIT && code.as_i64() == Some(GIT_FATAL_EXIT) => {
                return Some(wasted(WastedReason::Failed, None, None));
            }
            Some(code) if tool == TOOL_SHELL_CARGO && code.as_i64() != Some(EXIT_SUCCESS) => {
                return Some(StatsRecord::FailedTest {
                    agent: agent.to_owned(),
                    turn,
                    tool: tool.to_owned(),
                    bytes,
                });
            }
            _ => {}
        }
    }
    let key = (
        tool.to_owned(),
        sha256_hex(&arguments_text),
        sha256_hex(&without_handle(text)),
    );
    if seen.0.contains(&key) {
        let (_, args_sha256, result_sha256) = key;
        return Some(wasted(
            WastedReason::Repeated,
            Some(args_sha256),
            Some(result_sha256),
        ));
    }
    if seen.0.len() < MAX_REMEMBERED_CALLS {
        seen.0.insert(key);
    }
    None
}

/// What the agent reads of a `result`.
pub(crate) fn text_of(result: &Value) -> &str {
    let text = result.pointer("/content/0/text");
    text.and_then(Value::as_str).unwrap_or_default()
}

/// The exit code a command's `result` tells: null when it was stopped, and
/// none when `result` is of no command.
pub(crate) fn exit_code(result: &Value) -> Option<&Value> {
    result.pointer(&format!("/_meta/{}", EXIT_CODE_META.replace('/', "~1")))
}

/// `text` without its `output_read` handle lines.
fn without_handle(text: &str) -> String {
    text.lines()
        .filter(|line| !line.starts_with(FULL_OUTPUT_PREFIX))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Lower-case hex SHA-256 of `text`.
fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

#[cfg(test)]
#[path = "agent_stats_calls_tests.rs"]
mod tests;
