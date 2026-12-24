//! The big mark over the name: the r and the harness cursor, drawn with half
//! blocks. It follows the name's cursor, with each braille dot as a square.

use crate::home_logo::Cursor;
use crate::protocol_home::{Span, Style};

/// Columns and rows of a big cell: the r's, then the cursor's.
const COLS: usize = 8;
const ROWS: usize = 8;
/// Columns of the mark.
pub const WIDTH: usize = 2 * COLS;

/// The r: each character is half a row high.
const LETTER: &[&str] = &[
    "        ", "        ", "        ", "        ", " ###### ", " ##..## ", " ##...# ", " ##.... ",
    " ##.... ", " ##.... ",
];
/// What a filled pixel is in [`LETTER`].
const FILLED: u8 = b'#';
/// A big dot is this many pixels wide and high.
const DOT: usize = 3;
/// Pixels from one big dot to the next, across and down.
const DOT_STEP: (usize, usize) = (5, 4);
/// The first braille character, which has no dots.
const NO_DOTS: u32 = 0x2800;
/// The bit of each braille dot, by row, left then right.
const DOT_BITS: [[u32; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

/// One frame of the mark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    /// The r shows once the name's r is typed. Until then the cursor has its
    /// place.
    letter: bool,
    cursor: Cursor,
}

impl Mark {
    pub(crate) const fn new(letter: bool, cursor: Cursor) -> Self {
        Self { letter, cursor }
    }

    /// The mark's lines, all [`WIDTH`] columns wide.
    pub(crate) fn lines(self) -> Vec<Vec<Span>> {
        let cursor = |x, y| self.cursor.fills(x, y);
        (0..ROWS)
            .map(|row| {
                let cursor = Span::new(half_blocks(row, cursor), Style::Brand);
                if self.letter {
                    vec![Span::new(half_blocks(row, letter), Style::Normal), cursor]
                } else {
                    vec![cursor, Span::new(" ".repeat(COLS), Style::Normal)]
                }
            })
            .collect()
    }
}

impl Cursor {
    /// Whether the big cursor fills this pixel of its cell.
    fn fills(self, x: usize, y: usize) -> bool {
        match self {
            Self::Lit => true,
            Self::Dark => false,
            Self::Dots(braille) => {
                let dots = braille.chars().next().map_or(0, u32::from);
                let bit = DOT_BITS[y / DOT_STEP.1][x / DOT_STEP.0];
                let gap = x % DOT_STEP.0 >= DOT || y % DOT_STEP.1 >= DOT;
                !gap && dots.saturating_sub(NO_DOTS) & bit != 0
            }
        }
    }
}

/// Whether the r fills this pixel of its cell.
fn letter(x: usize, y: usize) -> bool {
    LETTER.get(y).is_some_and(|row| row.as_bytes()[x] == FILLED)
}

/// Row `row` of a big cell: two pixels in each character.
fn half_blocks(row: usize, fills: impl Fn(usize, usize) -> bool) -> String {
    (0..COLS)
        .map(|x| match (fills(x, 2 * row), fills(x, 2 * row + 1)) {
            (true, true) => '█',
            (true, false) => '▀',
            (false, true) => '▄',
            (false, false) => ' ',
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(mark: Mark) -> Vec<String> {
        let lines = mark.lines().into_iter();
        lines
            .map(|line| line.iter().map(|s| s.text.as_str()).collect())
            .collect()
    }

    /// The end of the animation: the r and an h of seven squares.
    #[test]
    fn it_ends_as_an_r_and_an_h_in_dots() {
        let lines = drawn(Mark::new(true, Cursor::Dots("⣷")));
        assert_eq!(
            lines,
            [
                "        ███     ",
                "        ▀▀▀     ",
                " ██▀▀██ ███  ███",
                " ██   ▀ ▀▀▀  ▀▀▀",
                " ██     ███  ███",
                "        ▀▀▀  ▀▀▀",
                "        ███  ███",
                "        ▀▀▀  ▀▀▀",
            ]
        );
    }

    #[test]
    fn the_cursor_waits_in_the_place_of_the_r() {
        let lines = drawn(Mark::new(false, Cursor::Lit));
        assert!(lines.iter().all(|l| *l == "████████        "), "{lines:?}");
    }
}
