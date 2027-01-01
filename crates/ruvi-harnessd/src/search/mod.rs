//! Looking for problems in an agent's change with another AI
//! (`docs/reviewer-design.md` §4): what it reads, what it is asked, and
//! which part of its answer counts.
//!
//! This module decides from data alone. The AI and its sandbox are its
//! caller's.

mod answer;
mod lines;
mod pieces;
pub mod prove;

pub use self::answer::{Finding, MAX_FINDINGS, MAX_TEST_BYTES, answer_of, findings_of, question};
pub use self::lines::{Line, Side, lines_of};
pub use self::pieces::{Change, FileText, Piece, pieces_of};

/// Bytes of code in two tokens, about: 3.5 each (`docs/reviewer-design.md` §4).
const BYTES_IN_TWO_TOKENS: usize = 7;

/// The most bytes that about `tokens` have.
#[must_use]
pub const fn bytes_of(tokens: usize) -> usize {
    tokens.saturating_mul(BYTES_IN_TWO_TOKENS) / 2
}

/// How many of `pieces` one part of the search reads, and about how many
/// tokens they are. A part has at least one, whatever its size.
#[must_use]
pub fn one_part(pieces: &[Piece], max_tokens: usize) -> (usize, usize) {
    let (mut count, mut tokens) = (0, 0);
    for piece in pieces {
        let more = (piece.text.len() * 2).div_ceil(BYTES_IN_TWO_TOKENS);
        if count > 0 && tokens + more > max_tokens {
            break;
        }
        count += 1;
        tokens += more;
    }
    (count, tokens)
}

#[cfg(test)]
mod tests;
