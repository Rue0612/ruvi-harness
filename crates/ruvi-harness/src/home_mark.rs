//! The big mark over the name: the r and the harness cursor, a block with a
//! missing corner and dots around it. The cursor is whole while `ruvi` is
//! typed. Then it builds itself from the bottom up, with the dots flying into
//! it, and again after each blink.

use ruvi_plugin_sdk::protocol::{Span, Style};

use crate::mode::span;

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
/// Braille dots in a character, across and down, and the bit of each.
const DOT_COLS: i32 = 2;
const DOT_ROWS: i32 = 4;
const DOT_BITS: [[u32; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];
/// The braille character without dots.
const NO_DOTS: char = '\u{2800}';
/// The missing corner, in braille dots: where the last ones fly to.
const CORNER: (i32, i32) = (14, 10);
/// Frames a dot takes from its place in the finished mark into the cursor.
const FLIGHT: i32 = 4;

/// The big cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Big {
    #[default]
    Dark,
    /// The terminal's plain cursor.
    Block,
    /// Frame `frame` of the `of` it takes to build itself.
    Building {
        frame: usize,
        of: usize,
    },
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
        let margin = span(" ".repeat(DOTS_WIDTH), Style::Normal);
        let cursor = self.cursor.rows();
        let lines = MARK.iter().zip(cursor);
        lines
            .map(|((letter, _), cursor)| {
                let cursor = span(cursor, Style::Brand);
                if self.letter {
                    let letter = span(*letter, Style::Normal);
                    vec![margin.clone(), letter, cursor]
                } else {
                    let rest = " ".repeat(letter.chars().count());
                    vec![margin.clone(), cursor, span(rest, Style::Normal)]
                }
            })
            .collect()
    }
}

impl Big {
    /// What the cursor shows, row by row.
    fn rows(self) -> Vec<String> {
        let dots = match self {
            Self::Building { frame, of } => flying(frame, of),
            _ => Vec::new(),
        };
        let rows = MARK.iter().enumerate();
        rows.map(|(row, (_, whole))| {
            let cells = whole.chars().enumerate();
            cells
                .map(|(col, cell)| match self {
                    Self::Whole => cell,
                    Self::Block if row >= BLOCK_TOP && col < BLOCK_WIDTH => FULL,
                    Self::Dark | Self::Block => EMPTY,
                    Self::Building { frame, of } => piece(row, col, cell, frame, of)
                        .or_else(|| dots_at(&dots, row, col))
                        .unwrap_or(EMPTY),
                })
                .collect()
        })
        .collect()
    }
}

/// The piece of the block at `row` and `col` in frame `frame` of `of`, once
/// it came: from the bottom row up, all of them full in the last frame.
fn piece(row: usize, col: usize, cell: char, frame: usize, of: usize) -> Option<char> {
    if cell != FULL {
        return None;
    }
    let in_a_row = BLOCK_WIDTH / PIECE_WIDTH;
    let place = (MARK.len() - 1 - row) * in_a_row + col / PIECE_WIDTH;
    let pieces = (MARK.len() - BLOCK_TOP) * in_a_row;
    let births = of.saturating_sub(FILLING.len());
    let age = frame.checked_sub(place * births / pieces)?;
    Some(FILLING.get(age).copied().unwrap_or(FULL))
}

/// Where the dots are in frame `frame` of `of`, in braille dots. They come
/// from outside, over their places in the finished mark, and fly into the
/// top of what is built. The last ones stop in their places.
fn flying(frame: usize, of: usize) -> Vec<(i32, i32)> {
    let left = signed((of - 1).saturating_sub(frame));
    let last = signed(of - 1).max(1);
    let bottom = signed(MARK.len()) * DOT_ROWS;
    let to = (CORNER.0, CORNER.1 + (bottom - CORNER.1) * left / last);
    let waves = (0..)
        .map(|wave| left + FLIGHT - wave * FLIGHT)
        .take_while(|away| *away > 0);
    let at = |from: i32, to: i32, away: i32| to + ((from - to) * away).div_euclid(FLIGHT);
    let resting = resting();
    waves
        .flat_map(|away| {
            let dots = resting.iter();
            dots.map(move |(x, y)| (at(*x, to.0, away), at(*y, to.1, away)))
        })
        .collect()
}

/// The dots of the finished mark.
fn resting() -> Vec<(i32, i32)> {
    let mut dots = Vec::new();
    for (row, (_, whole)) in MARK.iter().enumerate() {
        for (col, cell) in whole.chars().enumerate() {
            let bits = u32::from(cell).wrapping_sub(u32::from(NO_DOTS));
            if bits > 0xFF {
                continue;
            }
            for (y, line) in DOT_BITS.iter().enumerate() {
                for (x, bit) in line.iter().enumerate() {
                    if bits & bit != 0 {
                        let col = signed(col) * DOT_COLS + signed(x);
                        dots.push((col, signed(row) * DOT_ROWS + signed(y)));
                    }
                }
            }
        }
    }
    dots
}

/// The character at `row` and `col` with those of `dots` that are in it.
fn dots_at(dots: &[(i32, i32)], row: usize, col: usize) -> Option<char> {
    let (left, top) = (signed(col) * DOT_COLS, signed(row) * DOT_ROWS);
    let bits = dots.iter().fold(0, |bits, (x, y)| {
        let line = usize::try_from(y - top).ok().and_then(|y| DOT_BITS.get(y));
        let bit = usize::try_from(x - left)
            .ok()
            .and_then(|x| line?.get(x).copied());
        bits | bit.unwrap_or(0)
    });
    (bits != 0).then(|| char::from_u32(u32::from(NO_DOTS) + bits))?
}

/// The mark's few rows and columns as signed numbers.
fn signed(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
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

    fn building(of: usize) -> Vec<Vec<String>> {
        (0..of)
            .map(|frame| drawn(Big::Building { frame, of }))
            .collect()
    }

    /// Nothing jumps when the building ends, however long it takes.
    #[test]
    fn the_last_step_is_the_finished_mark() {
        for of in [4, 8, 17] {
            assert_eq!(building(of)[of - 1], drawn(Big::Whole));
        }
        for (line, (letter, cursor)) in drawn(Big::Whole).iter().zip(MARK) {
            assert_eq!(*line, format!("        {letter}{cursor}"));
        }
    }

    /// The block only grows, from the bottom.
    #[test]
    fn it_builds_from_the_bottom_up() {
        let full = |lines: &Vec<String>| lines.concat().matches(FULL).count();
        let frames = building(17);
        assert!(frames.windows(2).all(|w| full(&w[0]) <= full(&w[1])));
        assert!(frames[0][MARK.len() - 1].contains(FILLING[0]));
        let height = |lines: &Vec<String>| lines.iter().position(|l| l.contains("████████"));
        assert_eq!(height(&frames[0]), None);
        assert_eq!(height(&frames[16]), Some(BLOCK_TOP + 1));
    }

    /// A wave of dots gets nearer to where it goes in every frame.
    #[test]
    fn the_dots_fly_into_the_cursor() {
        let of = 17;
        let count = resting().len();
        let last = flying(of - 1, of);
        assert_eq!(last, resting());
        // One frame before a wave goes in, it is on top of what is built.
        let near = |(_, y): &(i32, i32)| (20..30).contains(y);
        assert!(flying(7, of).iter().any(near));
        let before = flying(of - 2, of);
        let away = |dots: &[(i32, i32)]| -> i32 {
            let far = |(x, y): &(i32, i32)| (x - CORNER.0).abs() + (y - CORNER.1).abs();
            dots.iter().map(far).sum()
        };
        assert!(away(&before[..count]) > away(&last));
    }

    #[test]
    fn the_cursor_waits_in_the_place_of_the_r() {
        let lines = Mark::new(false, Big::Block).lines();
        assert_eq!(lines[BLOCK_TOP][1].text, "████████        ");
    }
}
