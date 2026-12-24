//! The home's logo: the big mark and, under it, the name, both on the frames
//! of the brand guide's animation (`docs/brand/README.md`, "Animation").
//!
//! `ruvi` is typed, the small cursor becomes a braille spinner while `arness` forms
//! from dots, then it blinks on the h, rebuilding its dots, and stays lit.
//! After the last frame nothing is sent, so an idle Ruvi uses no CPU.

use std::time::Duration;

use ruvi_harnessd::config::HomeConfig;

use crate::home_mark::{self, Big, Mark};
use crate::protocol_home::{Span, Style};

/// The first word of the name, which is typed.
const TYPED: &str = "ruvi";
/// The second word: its h is the cursor, the rest forms from dots.
const FORMED: &str = "harness";
/// The whole cursor cell in dots, before it comes apart.
const WHOLE: &str = "⣿";
/// Frames the whole cell stays.
const WHOLE_FRAMES: u32 = 2;
/// One dot missing, walking around.
const SPINNER: &[&str] = &["⣾", "⣽", "⣻", "⢿", "⡿", "⣟", "⣯", "⣷"];
/// A letter settling out of dots.
const SETTLING: &[&str] = &["⡀", "⠄", "⢂", "⡡", "⢕", "⡵", "⣫", "⣷", "⣿"];
/// The cursor filling from the bottom.
const REBUILDING: &[&str] = &["⣀", "⣤", "⣶", "⣷"];
/// Frames of the spinner before the first blink.
const SPINNER_FRAMES: usize = 17;
/// Frames the big cursor still needs, after a blink, once the small one is
/// rebuilt and lit.
const LIT_FRAMES: u32 = 4;
/// Frames the big cursor takes to build itself again after a blink.
const REBUILD_FRAMES: usize = REBUILDING.len() + LIT_FRAMES as usize;
/// Each letter starts this many fifths of a frame after the one before it.
const LETTER_DELAY: usize = 7;
/// Fifths in a frame, and how old a letter is when it turns from the brand
/// color to the text's, and when it is formed.
const FIFTHS: usize = 5;
const TURNS: usize = 3 * FIFTHS;
const FORMS: usize = 6 * FIFTHS;

/// One frame of the name and how long it stays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub mark: Mark,
    pub name: Vec<Span>,
    pub lasts: Duration,
}

/// The cursor's cell.
#[derive(Clone, Copy)]
enum Cursor {
    Lit,
    Dark,
    Dots(&'static str),
}

/// The cursor on `letter`, in reverse video when lit.
fn cursor(state: Cursor, letter: &str) -> Span {
    match state {
        Cursor::Lit => Span {
            bg: Some(Style::Brand),
            ..Span::new(letter, Style::Background)
        },
        Cursor::Dark => Span::new(letter, Style::Normal),
        Cursor::Dots(dots) => Span::new(dots, Style::Brand),
    }
}

/// `spans`, filled up to the width of the whole name so it never moves.
fn name(mut spans: Vec<Span>) -> Vec<Span> {
    let used: usize = spans.iter().map(|s| s.text.chars().count()).sum();
    let width = TYPED.len() + 1 + FORMED.len();
    spans.push(Span::new(
        " ".repeat(width.saturating_sub(used)),
        Style::Normal,
    ));
    spans
}

/// The letters of `harness` after the h.
fn rest_of_formed() -> Span {
    Span::new(&FORMED[1..], Style::Normal)
}

/// The whole name with the cursor on the h.
fn finished(state: Cursor) -> (Mark, Vec<Span>) {
    let line = name(vec![
        Span::new(format!("{TYPED} "), Style::Normal),
        cursor(state, &FORMED[..1]),
        rest_of_formed(),
    ]);
    (Mark::new(true, Big::Whole), line)
}

/// The letter `index` of `arness` in spinner frame `frame`, once it shows.
fn forming(index: usize, frame: usize) -> Option<Span> {
    let age = (frame * FIFTHS).checked_sub(index * LETTER_DELAY)?;
    if age >= FORMS {
        let letter = FORMED.chars().nth(index + 1)?;
        return Some(Span::new(letter, Style::Normal));
    }
    // 1.6 steps a frame.
    let step = (age * 8 / 25).min(SETTLING.len() - 1);
    let style = if age < TURNS {
        Style::Brand
    } else {
        Style::Normal
    };
    Some(Span::new(SETTLING[step], style))
}

/// Every frame of the animation, in order. With it off, only the last one.
#[must_use]
pub fn frames(config: &HomeConfig) -> Vec<Frame> {
    let (mark, line) = finished(Cursor::Lit);
    let last = Frame {
        mark,
        name: line,
        lasts: Duration::ZERO,
    };
    if !config.animation {
        return vec![last];
    }
    let mut frames = Vec::new();
    let mut add = |(mark, name): (Mark, Vec<Span>), millis: u64| {
        let lasts = Duration::from_millis(millis);
        frames.push(Frame { mark, name, lasts });
    };
    let typed = |text: &str, state| {
        let line = name(vec![Span::new(text, Style::Normal), cursor(state, " ")]);
        let big = match state {
            Cursor::Lit => Big::Block,
            // It comes apart, and builds itself in the next frames.
            Cursor::Dark | Cursor::Dots(_) => Big::Dark,
        };
        (Mark::new(!text.is_empty(), big), line)
    };
    add(typed("", Cursor::Lit), config.blink_ms);
    add(typed("", Cursor::Dark), config.blink_ms);
    add(typed("", Cursor::Lit), config.start_ms);
    for end in 1..TYPED.len() {
        add(typed(&TYPED[..end], Cursor::Lit), config.type_ms);
    }
    add(typed(TYPED, Cursor::Lit), config.hold_ms);
    let after = format!("{TYPED} ");
    add(typed(&after, Cursor::Lit), config.blink_ms);
    add(typed(&after, Cursor::Dark), config.start_ms);
    add(typed(&after, Cursor::Lit), config.start_ms);
    add(
        typed(&after, Cursor::Dots(WHOLE)),
        config.frame_ms * u64::from(WHOLE_FRAMES),
    );
    for frame in 0..SPINNER_FRAMES {
        let spinner = Cursor::Dots(SPINNER[frame % SPINNER.len()]);
        let mut spans = vec![Span::new(&*after, Style::Normal), cursor(spinner, " ")];
        spans.extend((0..FORMED.len() - 1).map_while(|index| forming(index, frame)));
        add(
            (
                Mark::new(
                    true,
                    Big::Building {
                        frame,
                        of: SPINNER_FRAMES,
                    },
                ),
                name(spans),
            ),
            config.frame_ms,
        );
    }
    for dots in REBUILDING {
        add(finished(Cursor::Dots(dots)), config.frame_ms);
    }
    let already_lit = u64::from(LIT_FRAMES) * config.frame_ms;
    for blink in 0..config.blinks {
        let lit = if blink == 0 { 0 } else { already_lit };
        add(finished(Cursor::Lit), config.blink_ms.saturating_sub(lit));
        let (_, line) = finished(Cursor::Dark);
        add((Mark::new(true, Big::Dark), line), config.blink_ms);
        for frame in 0..REBUILD_FRAMES {
            let small = REBUILDING
                .get(frame)
                .map_or(Cursor::Lit, |d| Cursor::Dots(d));
            let big = Big::Building {
                frame,
                of: REBUILD_FRAMES,
            };
            add((Mark::new(true, big), finished(small).1), config.frame_ms);
        }
    }
    frames.push(last);
    frames
}

/// What `frame` shows: the mark with the name under it.
#[must_use]
pub fn logo(frame: &Frame) -> Vec<Vec<Span>> {
    let mut lines = frame.mark.lines();
    let width: usize = frame.name.iter().map(|s| s.text.chars().count()).sum();
    let left = home_mark::WIDTH.saturating_sub(width) / 2;
    let mut line = vec![Span::new(" ".repeat(left), Style::Normal)];
    line.extend_from_slice(&frame.name);
    lines.push(Vec::new());
    lines.push(line);
    lines
}

#[cfg(test)]
#[path = "home_logo_tests.rs"]
mod tests;
