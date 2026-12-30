//! An agent's notes as the text that the user reads and changes, and back.
//!
//! ```text
//! Note 1 of 2
//! Search is called `picker` here
//!
//! It opens with a search.
//! at src/picker.rs open
//! ```

use std::fmt::Write as _;

use ruvi_harnessd::agent_memory_answer::NoteText;

/// Starts a line that names a place of the note, after its text.
const AT: &str = "at ";

fn heading(number: usize, all: usize) -> String {
    format!("Note {number} of {all}")
}

/// The file before the notes are in it: a line over each of `all` notes.
pub(crate) fn headings(all: usize) -> String {
    (1..=all).map(|n| heading(n, all) + "\n").collect()
}

/// `notes`, each under its heading, with a blank line after all but the last.
pub(crate) fn to_text(notes: &[NoteText]) -> String {
    let all = notes.len();
    let mut text = String::new();
    for (at, note) in notes.iter().enumerate() {
        if at > 0 {
            text.push('\n');
        }
        let _ = writeln!(text, "{}\n{}", heading(at + 1, all), one(note, all));
    }
    text
}

/// One note, without its heading.
fn one(note: &NoteText, all: usize) -> String {
    let mut text = format!("{}\n\n{}", note.title, note.text);
    for place in &note.at {
        let _ = write!(text, "\n{AT}{place}");
    }
    let lines = text.lines().map(|line| {
        // An agent wrote the note: a line of it is never a heading.
        let is_heading = (1..=all).any(|n| line == heading(n, all));
        let start = if is_heading { " " } else { "" };
        format!("{start}{line}")
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// The notes that `text` has under the headings of `notes`, as the user left
/// them. A heading with nothing under it is a note that is not kept.
pub(crate) fn from_text(text: &str, notes: &[NoteText], shown: &[NoteText]) -> Vec<NoteText> {
    let all = notes.len();
    let mut parts: Vec<Vec<&str>> = vec![Vec::new(); all];
    let mut under = None;
    for line in text.lines() {
        if let Some(at) = (0..all).find(|at| line == heading(at + 1, all)) {
            under = Some(at);
        } else if let Some(at) = under {
            parts[at].push(line);
        }
    }
    let parts = parts.iter().map(|lines| lines.join("\n"));
    let parts = parts.zip(notes.iter().zip(shown));
    parts
        .filter(|(part, _)| !part.trim().is_empty())
        .map(|(part, (note, shown))| {
            if part.trim() == one(shown, all).trim() {
                // Never read back from the text what the user didn't touch.
                NoteText {
                    id: note.id.clone(),
                    ..shown.clone()
                }
            } else {
                read(part.trim(), &note.id)
            }
        })
        .collect()
}

/// The note `id` as the user wrote it in `text`.
fn read(text: &str, id: &str) -> NoteText {
    let (title, rest) = text.split_once('\n').unwrap_or((text, ""));
    let mut lines: Vec<&str> = rest.trim().lines().collect();
    let mut at = Vec::new();
    while let Some(place) = lines.last().and_then(|line| line.trim().strip_prefix(AT)) {
        at.insert(0, place.trim().to_owned());
        lines.pop();
    }
    NoteText {
        id: id.to_owned(),
        title: title.trim().to_owned(),
        text: lines.join("\n").trim().to_owned(),
        at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: &str, title: &str, text: &str, at: &[&str]) -> NoteText {
        NoteText {
            id: id.to_owned(),
            title: title.to_owned(),
            text: text.to_owned(),
            at: at.iter().map(|&at| at.to_owned()).collect(),
        }
    }

    fn two() -> Vec<NoteText> {
        vec![
            note(
                "n1",
                "The picker",
                "Look.\n\nThen go.",
                &["a.rs open", "b.md"],
            ),
            note("n2", "Tests", "Command: cargo test day\nAlone.", &["c.rs"]),
        ]
    }

    #[test]
    fn the_text_has_every_note_and_reads_back_the_same() {
        let text = to_text(&two());
        assert_eq!(
            text,
            "Note 1 of 2\nThe picker\n\nLook.\n\nThen go.\nat a.rs open\nat b.md\n\n\
             Note 2 of 2\nTests\n\nCommand: cargo test day\nAlone.\nat c.rs\n"
        );
        assert_eq!(from_text(&text, &two(), &two()), two());
        assert_eq!(from_text(&headings(2), &two(), &two()), []);
    }

    /// Ruvi writes only what was kept, under the headings of all.
    #[test]
    fn what_the_user_changed_is_read_and_the_rest_is_as_it_was() {
        let text =
            "Note 1 of 2\nNote 2 of 2\n Tests of a day \n\nRun them.\n\nat c.rs add\nat d.rs\n\n";
        let kept = from_text(text, &two(), &two());
        let changed = note("n2", "Tests of a day", "Run them.", &["c.rs add", "d.rs"]);
        assert_eq!(kept, [changed]);
    }

    /// A line that reads like a place, or like a heading, is the note's own
    /// text while nobody changed it.
    #[test]
    fn a_note_can_not_pass_for_another() {
        let sly = note("n1", "One", "Note 2 of 2\nat the end", &["a.rs"]);
        let notes = [sly, note("n2", "Two", "x", &["b.rs"])];
        let text = to_text(&notes);
        assert_eq!(text.lines().filter(|l| *l == "Note 2 of 2").count(), 1);
        assert_eq!(from_text(&text, &notes, &notes), notes);
    }
}
