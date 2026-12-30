//! Why Cargo ended without a result, from what it wrote to stderr.
//!
//! The JSON messages and libtest's output say nothing of a run that stopped
//! before it built or tested anything: Cargo tells that only on stderr.

use super::cargo::plural;
use super::clean_line;

/// Most lines kept from Cargo's error.
pub const MAX_ERROR_LINES: usize = 20;

/// How a line of Cargo or rustc that starts an error begins.
const ERROR_STARTS: [&str; 2] = ["error:", "error["];
/// What Cargo says when a crate is not on the computer and it may not
/// download: the first for a crate in `Cargo.lock`, the second for one that
/// it can't find.
const NOT_DOWNLOADED: [&str; 2] = ["--offline was specified", "offline mode ("];
/// How Cargo begins the line that says that a crate does not build. The
/// code that rustc quotes before it may hold any text.
const DOES_NOT_BUILD: &str = "error: could not compile";

/// Cargo's error in `stderr`: its lines from the first error on, at most
/// [`MAX_ERROR_LINES`] and how many more there are. Empty when it has none.
#[must_use]
pub fn error_lines(stderr: &str) -> Vec<String> {
    let mut rest = stderr
        .lines()
        .skip_while(|line| !ERROR_STARTS.iter().any(|start| line.starts_with(start)))
        .filter(|line| !line.trim().is_empty());
    let mut lines: Vec<String> = rest
        .by_ref()
        .take(MAX_ERROR_LINES)
        .map(clean_line)
        .collect();
    let hidden = rest.count();
    if hidden > 0 {
        lines.push(format!(
            "{} not shown",
            plural(hidden, "more line", "more lines")
        ));
    }
    lines
}

/// Whether Cargo stopped because a crate is not on this computer.
#[must_use]
pub fn misses_crate(stderr: &str) -> bool {
    let has = |text: &str| stderr.contains(text);
    NOT_DOWNLOADED.into_iter().any(has)
        && !stderr.lines().any(|line| line.starts_with(DOES_NOT_BUILD))
}

#[cfg(test)]
#[path = "stopped_tests.rs"]
mod tests;
