//! Compactor for `cargo --message-format=json` output.
//!
//! Keeps the build result and each distinct error and warning, with its code,
//! primary location and the label of the primary span. Drops artifact
//! notices, notes, `help` children and rustc's own summary lines, which the
//! full text behind the caller's handle still holds.

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::Value;

use super::clean_line;

/// Most diagnostics rendered, errors first; the rest are counted.
pub const MAX_SHOWN_DIAGNOSTICS: usize = 20;

/// `reason` of a cargo message that carries a rustc diagnostic.
const REASON_COMPILER_MESSAGE: &str = "compiler-message";
/// `reason` of the final cargo message, which carries `success`.
const REASON_BUILD_FINISHED: &str = "build-finished";
/// rustc level of a warning.
const LEVEL_WARNING: &str = "warning";
/// Prefix of every rustc error level (`error`, `error: internal compiler error`).
const LEVEL_ERROR_PREFIX: &str = "error";
/// Start of rustc's "aborting due to N previous errors" summary.
const SUMMARY_ABORTING: &str = "aborting due to";
/// Ends of rustc's "N warning(s) emitted" summary.
const SUMMARY_WARNINGS_EMITTED: &[&str] = &["warning emitted", "warnings emitted"];

/// Severity of a kept diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Level {
    /// A compile error, including internal compiler errors.
    Error,
    /// A warning or lint.
    Warning,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
        }
    }
}

/// Where the primary span of a diagnostic starts.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Location {
    /// File path as rustc printed it, relative to the workspace root.
    pub file: String,
    /// 1-based line.
    pub line: u64,
    /// 1-based column.
    pub column: u64,
}

/// One distinct error or warning.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Diagnostic {
    /// Severity.
    pub level: Level,
    /// Error or lint code, such as `E0308` or `unused_variables`.
    pub code: Option<String>,
    /// Main message.
    pub message: String,
    /// Label of the primary span, such as ``expected `u32`, found `&str` ``.
    pub label: Option<String>,
    /// Start of the primary span, if the diagnostic has one.
    pub location: Option<Location>,
}

/// What a `cargo` run came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CargoReport {
    /// `build-finished` result, or `None` when the stream has none.
    pub success: Option<bool>,
    /// Distinct errors, in order of first appearance.
    pub errors: Vec<Diagnostic>,
    /// Distinct warnings, in order of first appearance.
    pub warnings: Vec<Diagnostic>,
    /// Non-empty lines that were not cargo JSON messages.
    pub unparsed_lines: usize,
}

#[derive(Deserialize)]
struct RawCode {
    code: String,
}

#[derive(Deserialize)]
struct RawSpan {
    file_name: String,
    line_start: u64,
    column_start: u64,
    is_primary: bool,
    label: Option<String>,
}

#[derive(Deserialize)]
struct RawDiagnostic {
    message: String,
    code: Option<RawCode>,
    level: String,
    spans: Vec<RawSpan>,
}

/// Parses a `cargo --message-format=json` stream (one JSON object per line).
///
/// A diagnostic seen twice (the same file built for two targets) is kept once.
#[must_use]
pub fn compact_cargo_json(stream: &str) -> CargoReport {
    let mut report = CargoReport::default();
    let mut seen = HashSet::new();
    for line in stream.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(mut value) = serde_json::from_str::<Value>(line) else {
            report.unparsed_lines += 1;
            continue;
        };
        match value.get("reason").and_then(Value::as_str) {
            Some(REASON_BUILD_FINISHED) => {
                report.success = value.get("success").and_then(Value::as_bool);
            }
            Some(REASON_COMPILER_MESSAGE) => {
                let Some(diagnostic) = keep(value.get_mut("message").map(Value::take)) else {
                    continue;
                };
                if seen.insert(diagnostic.clone()) {
                    match diagnostic.level {
                        Level::Error => report.errors.push(diagnostic),
                        Level::Warning => report.warnings.push(diagnostic),
                    }
                }
            }
            Some(_) => {}
            None => report.unparsed_lines += 1,
        }
    }
    report
}

/// Turns a raw rustc diagnostic into a kept one, or `None` for notes, help
/// and rustc's summary lines.
fn keep(raw: Option<Value>) -> Option<Diagnostic> {
    let raw: RawDiagnostic = serde_json::from_value(raw?).ok()?;
    let level = if raw.level == LEVEL_WARNING {
        Level::Warning
    } else if raw.level.starts_with(LEVEL_ERROR_PREFIX) {
        Level::Error
    } else {
        return None;
    };
    if raw.spans.is_empty() && is_summary(&raw.message) {
        return None;
    }
    let primary = raw.spans.into_iter().find(|s| s.is_primary);
    Some(Diagnostic {
        level,
        code: raw.code.map(|c| c.code),
        message: raw.message,
        label: primary.as_ref().and_then(|s| s.label.clone()),
        location: primary.map(|s| Location {
            file: s.file_name,
            line: s.line_start,
            column: s.column_start,
        }),
    })
}

fn is_summary(message: &str) -> bool {
    message.starts_with(SUMMARY_ABORTING)
        || SUMMARY_WARNINGS_EMITTED
            .iter()
            .any(|end| message.ends_with(end))
}

impl CargoReport {
    /// Renders the report: a status line, then one line per diagnostic, errors
    /// first, at most [`MAX_SHOWN_DIAGNOSTICS`].
    #[must_use]
    pub fn render(&self) -> String {
        let status = match self.success {
            Some(true) => "ok",
            Some(false) => "failed",
            None => "no result",
        };
        let mut lines = vec![format!(
            "cargo: {status}, {}, {}",
            plural(self.errors.len(), "error", "errors"),
            plural(self.warnings.len(), "warning", "warnings"),
        )];
        let all = self.errors.iter().chain(&self.warnings);
        lines.extend(
            all.clone()
                .take(MAX_SHOWN_DIAGNOSTICS)
                .map(render_diagnostic),
        );
        let hidden = all.count().saturating_sub(MAX_SHOWN_DIAGNOSTICS);
        if hidden > 0 {
            lines.push(format!(
                "{} not shown",
                plural(hidden, "more diagnostic", "more diagnostics")
            ));
        }
        if self.unparsed_lines > 0 {
            lines.push(format!(
                "{} not cargo JSON",
                plural(self.unparsed_lines, "line was", "lines were")
            ));
        }
        lines.join("\n")
    }
}

fn render_diagnostic(d: &Diagnostic) -> String {
    let code = d
        .code
        .as_ref()
        .map(|c| format!("[{c}]"))
        .unwrap_or_default();
    let at = d
        .location
        .as_ref()
        .map(|a| format!(" {}:{}:{}", a.file, a.line, a.column))
        .unwrap_or_default();
    let label = d
        .label
        .as_deref()
        .filter(|l| !l.is_empty())
        .map(|l| format!(" ({l})"))
        .unwrap_or_default();
    clean_line(&format!(
        "{}{code}{at}: {}{label}",
        d.level.as_str(),
        d.message
    ))
}

/// `"1 error"`, `"2 errors"`.
pub(super) fn plural(n: usize, singular: &str, plural: &str) -> String {
    format!("{n} {}", if n == 1 { singular } else { plural })
}

#[cfg(test)]
#[path = "cargo_tests.rs"]
mod tests;
