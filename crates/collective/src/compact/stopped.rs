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
/// What Cargo says once it built or ran something, and that failed. It looks
/// for every crate before, so none is missing then, and all else in its
/// output may be the words of a program. A program may leave its last line
/// open, so these can be anywhere in one.
const AFTER_A_START: [&str; 4] = [
    "error: could not compile",
    "error: failed to run custom build command",
    "error: test failed",
    "error: doctest failed",
];
/// A crate of `Cargo.lock` is not on the computer, and Cargo may not download.
const NO_DOWNLOAD: &str = "  attempting to make an HTTP request, but --offline was specified";
/// Cargo can't find a crate, and says that it did not look on the internet:
/// how the line starts now, and how it did in older versions.
const NOT_FOUND: [&str; 2] = [
    "note: offline mode (",
    "As a reminder, you're using offline mode (",
];
/// The crate is in a Git repository: how the line starts, and what follows
/// the repository's address.
const NO_CHECKOUT: [&str; 2] = ["  can't checkout from ", ": you are in the offline mode ("];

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

/// Whether Cargo stopped because a crate is not on this computer. `stderr` is
/// all that it wrote: a cut one may lack the line that says otherwise.
#[must_use]
pub fn misses_crate(stderr: &str) -> bool {
    if AFTER_A_START.iter().any(|text| stderr.contains(text)) {
        return false;
    }
    // Only whole lines of Cargo, as it indents them: what it quotes from a
    // manifest is further in.
    stderr.lines().any(|line| {
        let [checkout, offline] = NO_CHECKOUT;
        line == NO_DOWNLOAD
            || NOT_FOUND.iter().any(|start| line.starts_with(start))
            || (line.starts_with(checkout) && line.contains(offline))
    })
}

#[cfg(test)]
#[path = "stopped_tests.rs"]
mod tests;
