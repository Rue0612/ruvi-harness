//! Compactor for the human output of Rust's test harness (`cargo test`).
//!
//! libtest's JSON format is still unstable, so this reads the stable human
//! format. It keeps the summed `test result:` counts and, for each failed
//! test, the start of its captured output (the panic message and location).
//! Passing test lines, compile progress and backtrace hints are dropped.

use std::collections::HashMap;

use super::cargo::plural;
use super::clean_line;

/// Most failed tests rendered; the rest are counted.
pub const MAX_SHOWN_FAILURES: usize = 10;

/// Most captured output lines rendered per failed test.
pub const MAX_FAILURE_OUTPUT_LINES: usize = 8;

/// Indent of a failed test's output lines in the rendering.
const OUTPUT_INDENT: &str = "  ";
/// Start and end of a per-test result line: `test NAME ... RESULT`.
const RESULT_LINE_PREFIX: &str = "test ";
const RESULT_SEPARATOR: &str = " ... ";
/// Result word of a failed test.
const RESULT_FAILED: &str = "FAILED";
/// Suffix libtest adds to the name of a `#[should_panic]` test on its result
/// line but not on its output section header.
const SHOULD_PANIC_SUFFIX: &str = " - should panic";
/// Header of a test's captured output: `---- NAME stdout ----`.
const SECTION_PREFIX: &str = "---- ";
const SECTION_SUFFIX: &str = " stdout ----";
/// Lines that close a captured output section.
const SECTION_TERMINATORS: &[&str] = &["failures:", "successes:"];
/// Start of a binary's summary line, and the end of its status word.
const SUMMARY_PREFIX: &str = "test result: ";
const SUMMARY_STATUS_END: &str = ". ";
/// Status word of a run without failures.
const STATUS_OK: &str = "ok";
/// Captured line that only advertises backtraces.
const BACKTRACE_HINT_PREFIX: &str = "note: run with `RUST_BACKTRACE=1`";

/// Counts summed over every `test result:` line (unit, integration and doc
/// tests each print one).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TestTotals {
    /// Tests that passed.
    pub passed: u64,
    /// Tests that failed.
    pub failed: u64,
    /// Tests that were ignored.
    pub ignored: u64,
    /// Benchmarks that were measured.
    pub measured: u64,
    /// Tests left out by the name filter.
    pub filtered_out: u64,
}

/// One failed test and what it printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestFailure {
    /// Test name as libtest printed it.
    pub name: String,
    /// Captured output, without surrounding blank lines and backtrace hints.
    pub output: Vec<String>,
}

/// What a test run came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TestReport {
    /// Summed counts, or `None` when no binary printed a summary (it failed
    /// to build or crashed).
    pub totals: Option<TestTotals>,
    /// Failed tests, in order of their result lines.
    pub failures: Vec<TestFailure>,
}

/// Parses the human output of `cargo test` (stdout).
#[must_use]
pub fn compact_test_output(text: &str) -> TestReport {
    let mut report = TestReport::default();
    let mut failed_names = Vec::new();
    let mut sections: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut open: Option<&str> = None;
    for line in text.lines() {
        if let Some(name) = section_name(line) {
            open = Some(name);
            sections.entry(name).or_default();
            continue;
        }
        if SECTION_TERMINATORS.contains(&line) || line.starts_with(SUMMARY_PREFIX) {
            open = None;
        }
        if let Some(name) = open {
            sections.entry(name).or_default().push(line);
        } else if let Some(counts) = line.strip_prefix(SUMMARY_PREFIX) {
            add_totals(
                report.totals.get_or_insert_with(TestTotals::default),
                counts,
            );
        } else if let Some(name) = failed_name(line) {
            failed_names.push(name);
        }
    }
    report.failures = failed_names
        .into_iter()
        .map(|name| {
            let key = name.strip_suffix(SHOULD_PANIC_SUFFIX).unwrap_or(name);
            TestFailure {
                name: name.to_owned(),
                output: trim_output(sections.get(key).map_or(&[][..], Vec::as_slice)),
            }
        })
        .collect();
    report
}

fn section_name(line: &str) -> Option<&str> {
    line.strip_prefix(SECTION_PREFIX)?
        .strip_suffix(SECTION_SUFFIX)
}

fn failed_name(line: &str) -> Option<&str> {
    let (name, result) = line
        .strip_prefix(RESULT_LINE_PREFIX)?
        .rsplit_once(RESULT_SEPARATOR)?;
    (result.trim_end() == RESULT_FAILED).then_some(name)
}

/// Adds `"1 passed; 1 failed; …; finished in 0.00s"` after the status word.
fn add_totals(totals: &mut TestTotals, line: &str) {
    let counts = line
        .split_once(SUMMARY_STATUS_END)
        .map_or(line, |(_, rest)| rest);
    for part in counts.split("; ") {
        let Some((number, label)) = part.trim().split_once(' ') else {
            continue;
        };
        let Ok(n) = number.parse::<u64>() else {
            continue;
        };
        let field = match label {
            "passed" => &mut totals.passed,
            "failed" => &mut totals.failed,
            "ignored" => &mut totals.ignored,
            "measured" => &mut totals.measured,
            "filtered out" => &mut totals.filtered_out,
            _ => continue,
        };
        *field = field.saturating_add(n);
    }
}

fn trim_output(lines: &[&str]) -> Vec<String> {
    let kept: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| !l.starts_with(BACKTRACE_HINT_PREFIX))
        .collect();
    let start = kept
        .iter()
        .position(|l| !l.trim().is_empty())
        .unwrap_or(kept.len());
    let end = kept
        .iter()
        .rposition(|l| !l.trim().is_empty())
        .map_or(start, |i| i + 1);
    kept[start..end].iter().map(|l| (*l).to_owned()).collect()
}

impl TestReport {
    /// Renders the report: a status line with the totals, then each failed
    /// test with the start of its output, within [`MAX_SHOWN_FAILURES`] and
    /// [`MAX_FAILURE_OUTPUT_LINES`].
    #[must_use]
    pub fn render(&self) -> String {
        let mut lines = vec![self.status_line()];
        for failure in self.failures.iter().take(MAX_SHOWN_FAILURES) {
            lines.push(clean_line(&format!("{RESULT_FAILED} {}", failure.name)));
            lines.extend(
                failure
                    .output
                    .iter()
                    .take(MAX_FAILURE_OUTPUT_LINES)
                    .map(|l| clean_line(&format!("{OUTPUT_INDENT}{l}"))),
            );
            let cut = failure
                .output
                .len()
                .saturating_sub(MAX_FAILURE_OUTPUT_LINES);
            if cut > 0 {
                lines.push(format!(
                    "{OUTPUT_INDENT}{} not shown",
                    plural(cut, "more line", "more lines")
                ));
            }
        }
        let hidden = self.failures.len().saturating_sub(MAX_SHOWN_FAILURES);
        if hidden > 0 {
            lines.push(format!(
                "{} not shown",
                plural(hidden, "more failure", "more failures")
            ));
        }
        lines.join("\n")
    }

    fn status_line(&self) -> String {
        let Some(t) = self.totals else {
            return format!(
                "tests: no result, {} seen",
                plural(self.failures.len(), "failure", "failures")
            );
        };
        let status = if t.failed > 0 || !self.failures.is_empty() {
            RESULT_FAILED
        } else {
            STATUS_OK
        };
        let measured = if t.measured > 0 {
            format!(", {} measured", t.measured)
        } else {
            String::new()
        };
        format!(
            "tests: {status}, {} passed, {} failed, {} ignored, {} filtered out{measured}",
            t.passed, t.failed, t.ignored, t.filtered_out
        )
    }
}

#[cfg(test)]
#[path = "libtest_tests.rs"]
mod tests;
