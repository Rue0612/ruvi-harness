//! The big mark over the name: the r and the harness cursor, a block with a
//! missing corner that comes apart in dots. The cursor is whole while `ruvi`
//! is typed, then builds itself up from the bottom while `arness` forms, and
//! stays.

use crate::protocol_home::{Span, Style};

/// The finished mark, line by line: the r, then the cursor and its dots.
const MARK: &[(&str, &str)] = &[
    ("       ", "       ⠐⢀⠐⢀     "),
    ("       ", "         ⠶⠰⠆⠈⡀  "),
    ("       ", "██████    ⠛⠰⠆⠄⠁ "),
    ("       ", "████████      ⠁ "),
    ("       ", "████████        "),
    ("██▀▀██ ", "████████        "),
    ("██   ▀ ", "████████        "),
    ("██     ", "████████        "),
    ("       ", "████████        "),
    ("       ", "████████        "),
];
/// The first row of the block. Those above only have dots.
const BLOCK_TOP: usize = 2;
/// Columns of the block.
const BLOCK_WIDTH: usize = 8;
/// Columns of one piece of the block, which is about square.
const PIECE_WIDTH: usize = 2;
/// Columns the dots take right of the block. The mark is centered without
/// them.
const DOTS_WIDTH: usize = 8;
/// Columns of the mark, with the same margin on both sides.
pub const WIDTH: usize = 31;

const FULL: char = '█';
const EMPTY: char = ' ';
/// A new piece of the block fills from the bottom, one step a frame.
const FILLING: &[char] = &['⣀', '⣤', '⣶'];
/// Frames the cursor takes to build itself.
pub const BUILD_FRAMES: usize = 17;

/// The big cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Big {
    #[default]
    Dark,
    /// The terminal's plain cursor.
    Block,
    /// This many frames after the first pieces came.
    Building(usize),
    Whole,
}

/// One frame of the mark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    /// The r shows once the name's r is typed. Until then the cursor has its
    /// place.
    letter: bool,
    cursor: Big,
}

impl Mark {
    pub(crate) const fn new(letter: bool, cursor: Big) -> Self {
        Self { letter, cursor }
    }

    /// The mark's lines, all [`WIDTH`] columns wide.
    pub(crate) fn lines(self) -> Vec<Vec<Span>> {
        let pieces = pieces();
        let margin = Span::new(" ".repeat(DOTS_WIDTH), Style::Normal);
        let lines = MARK.iter().enumerate();
        lines
            .map(|(row, (letter, whole))| {
                let cells = whole.chars().enumerate();
                let cursor: String = cells
                    .map(|(col, cell)| self.cursor.cell(row, col, cell, pieces))
                    .collect();
                let cursor = Span::new(cursor, Style::Brand);
                if self.letter {
                    let letter = Span::new(*letter, Style::Normal);
                    vec![margin.clone(), letter, cursor]
                } else {
                    let rest = Span::new(" ".repeat(letter.chars().count()), Style::Normal);
                    vec![margin.clone(), cursor, rest]
                }
            })
            .collect()
    }
}

impl Big {
    /// What the cursor shows where the finished one has `cell`.
    fn cell(self, row: usize, col: usize, cell: char, pieces: usize) -> char {
        match self {
            Self::Dark => EMPTY,
            Self::Block if row >= BLOCK_TOP && col < BLOCK_WIDTH => FULL,
            Self::Block => EMPTY,
            Self::Whole => cell,
            Self::Building(_) if cell == EMPTY => EMPTY,
            Self::Building(frame) => {
                let births = BUILD_FRAMES - FILLING.len();
                let born = place(row, col, cell) * births / pieces;
                match frame.checked_sub(born) {
                    None => EMPTY,
                    Some(age) if cell == FULL => FILLING.get(age).copied().unwrap_or(cell),
                    Some(_) => cell,
                }
            }
        }
    }
}

/// When the piece at `row` and `col` comes: the block from the bottom row
/// up, then its dots, the nearest first.
fn place(row: usize, col: usize, cell: char) -> usize {
    if cell == FULL {
        let below = MARK.len() - 1 - row;
        below * BLOCK_WIDTH / PIECE_WIDTH + col / PIECE_WIDTH
    } else {
        (MARK.len() - BLOCK_TOP) * BLOCK_WIDTH / PIECE_WIDTH + col - BLOCK_WIDTH + 1
    }
}

/// How many places there are.
fn pieces() -> usize {
    let block = (MARK.len() - BLOCK_TOP) * BLOCK_WIDTH / PIECE_WIDTH;
    block + DOTS_WIDTH + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(cursor: Big) -> Vec<String> {
        let lines = Mark::new(true, cursor).lines().into_iter();
        lines
            .map(|line| line.iter().map(|s| s.text.as_str()).collect())
            .collect()
    }

    /// Nothing jumps when the building ends.
    #[test]
    fn the_last_step_is_the_finished_mark() {
        assert_eq!(drawn(Big::Building(BUILD_FRAMES - 1)), drawn(Big::Whole));
        for (line, (letter, cursor)) in drawn(Big::Whole).iter().zip(MARK) {
            assert_eq!(*line, format!("        {letter}{cursor}"));
        }
    }

    /// Pieces only come, from the bottom, and only where the finished mark
    /// has something.
    #[test]
    fn it_builds_from_the_bottom_up() {
        let filled = |cursor| -> Vec<bool> {
            let text = drawn(cursor).concat();
            text.chars().map(|c| c != EMPTY).collect()
        };
        for frame in 1..BUILD_FRAMES {
            let (before, after) = (
                filled(Big::Building(frame - 1)),
                filled(Big::Building(frame)),
            );
            assert!(before.iter().zip(&after).all(|(b, a)| !b || *a));
        }
        let first = drawn(Big::Building(0));
        assert!(first[MARK.len() - 1].contains(FILLING[0]));
        assert!(!first[..MARK.len() - 1].concat().contains(FILLING[0]));
    }

    #[test]
    fn the_cursor_waits_in_the_place_of_the_r() {
        let lines = Mark::new(false, Big::Block).lines();
        assert_eq!(lines[BLOCK_TOP][1].text, "████████        ");
    }
}
