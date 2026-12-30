//! Source-side compactors for `cargo` and test output (Wave 1.2, L0 in
//! `docs/memory-design.md` §7 "Compact at the source").
//!
//! Each compactor is a pure function from captured text to a small report
//! and a deterministic rendering of it. They never spawn a process or touch
//! the file system. The caller keeps the full text and attaches a handle to
//! it (`output_read`), so nothing is lost: the rendering only decides what
//! enters the agent's context first.
//!
//! The input is untrusted (build scripts and tests print whatever they like),
//! so every rendered line is stripped of control characters and capped in
//! length, and every list is capped in entries, with a count of what was left
//! out.

pub mod cargo;
pub mod libtest;
pub mod outputs;
pub mod stopped;

/// Longest rendered line, in characters, before it is cut with [`ELLIPSIS`].
pub const MAX_LINE_CHARS: usize = 240;

/// Marker appended to a line that was cut at [`MAX_LINE_CHARS`].
pub const ELLIPSIS: &str = "…";

/// Returns `text` on one line: control characters become spaces and the
/// result is cut at [`MAX_LINE_CHARS`] characters.
///
/// Escape sequences (colors) lose their escape byte and keep their printable
/// tail; tools are run without colors, so this only bounds hostile output.
#[must_use]
pub fn clean_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(MAX_LINE_CHARS));
    for (count, c) in text.trim_end().chars().enumerate() {
        if count == MAX_LINE_CHARS {
            out.push_str(ELLIPSIS);
            break;
        }
        out.push(if c.is_control() { ' ' } else { c });
    }
    out
}

/// Returns the largest byte index at or below `max.min(text.len())` that
/// falls on a UTF-8 character boundary.
///
/// Workspace MSRV is Rust `1.90`, so this stands in for
/// `str::floor_char_boundary` (stabilized in Rust `1.91.0`).
#[must_use]
pub fn floor_char_boundary(text: &str, max: usize) -> usize {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
