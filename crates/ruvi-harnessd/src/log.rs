//! The daemon's log, which is its stderr.

use std::io::{self, Write};

/// Writes a line, if it can: unlike with `eprintln!`, a full disk or a closed
/// pipe ends no thread.
pub(crate) fn say(message: &str) {
    let _ = writeln!(io::stderr(), "ruvi-harnessd: {message}");
}
