//! What the agent's calls to the daemon's own tools say about its task, for
//! the capsule of its chat (decision 0106): how its build and test commands
//! ended, and the symbols it edited.
//!
//! The daemon ran these calls, so nothing here is only the agent's word. The
//! commands and names are still the agent's text: one line, cut, with hidden
//! characters made visible.

use collective::capsule::Check;
use serde_json::Value;

use crate::agent_confirm::SUMMARY_LIMIT;
use crate::agent_pull_request::TOOL_PROPOSE_PULL_REQUEST;
use crate::agent_shell_cargo::TOOL_SHELL_CARGO;
use crate::agent_stats_calls::exit_code;
use crate::agent_surgical_edit::TOOL_EDIT_SYMBOL;
use crate::agent_verify::TOOL_VERIFY;
use crate::backend::permission::cut_chars;
use crate::hidden_chars::show_hidden;

/// Exit status of a command that succeeded.
const EXIT_SUCCESS: i64 = 0;
/// Between a path and a symbol in it.
const IN_FILE: &str = "#";

/// The facts of one turn, in the order they happened.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnFacts {
    /// How its commands ended.
    pub checks: Vec<Check>,
    /// The symbols it edited, as `<path>#<name>`.
    pub symbols: Vec<String>,
    /// The agent says that the user wants a pull request of it.
    pub for_pull_request: bool,
}

impl TurnFacts {
    /// Notes an answered call of `tool`.
    pub fn note(&mut self, tool: &str, arguments: &Value, result: &Value) {
        if result.get("isError").and_then(Value::as_bool) == Some(true) {
            return;
        }
        match tool {
            TOOL_SHELL_CARGO => self.note_check(&cargo_command(arguments), result),
            TOOL_VERIFY => self.note_check(TOOL_VERIFY, result),
            TOOL_EDIT_SYMBOL => {
                let text = |name: &str| arguments[name].as_str().unwrap_or_default();
                let symbol = format!("{}{IN_FILE}{}", text("path"), text("qualname"));
                self.symbols.push(one_line(&symbol));
            }
            TOOL_PROPOSE_PULL_REQUEST => self.for_pull_request = true,
            _ => {}
        }
    }

    /// One that was stopped has no exit code, and says nothing.
    fn note_check(&mut self, command: &str, result: &Value) {
        if let Some(code) = exit_code(result).and_then(Value::as_i64) {
            self.checks.push(Check {
                command: one_line(command),
                passed: code == EXIT_SUCCESS,
            });
        }
    }
}

fn cargo_command(arguments: &Value) -> String {
    let args = arguments["args"].as_array().into_iter().flatten();
    let words = std::iter::once("cargo").chain(args.filter_map(Value::as_str));
    words.collect::<Vec<_>>().join(" ")
}

fn one_line(text: &str) -> String {
    cut_chars(&show_hidden(text), SUMMARY_LIMIT)
}

#[cfg(test)]
#[path = "agent_turn_facts_tests.rs"]
mod tests;
