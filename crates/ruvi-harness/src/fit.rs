//! Fitting text to the columns of a window, counted as Ruvi counts them when
//! it wraps a line (harness decision `0092`).

use unicode_width::UnicodeWidthChar;

/// Where text was left out.
const CUT: char = '…';
/// Between a text of a column and what follows it, when the text was cut.
const GAP: usize = 2;

fn char_width(one: char) -> usize {
    one.width().unwrap_or(0)
}

/// The columns that `text` takes.
pub fn width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

/// The first of `chars` that fit in `most` columns.
fn kept(chars: impl Iterator<Item = char>, most: usize) -> Vec<char> {
    let mut used = 0;
    chars
        .take_while(|one| {
            used += char_width(*one);
            used <= most
        })
        .collect()
}

/// `text` in at most `most` columns, without its end when it is longer.
pub fn cut_end(text: &str, most: usize) -> String {
    if width(text) <= most {
        return text.to_owned();
    }
    if most == 0 {
        return String::new();
    }
    let start: String = kept(text.chars(), most - 1).into_iter().collect();
    format!("{}{CUT}", start.trim_end())
}

/// `text` in at most `most` columns, without its start when it is longer: for
/// a path, whose end says the most.
pub fn cut_start(text: &str, most: usize) -> String {
    if width(text) <= most {
        return text.to_owned();
    }
    if most == 0 {
        return String::new();
    }
    let end = kept(text.chars().rev(), most - 1);
    std::iter::once(CUT).chain(end.into_iter().rev()).collect()
}

/// `text` in rows of at most `columns`, with every character of it.
pub fn rows(text: &str, columns: usize) -> Vec<String> {
    let (mut rows, mut used) = (vec![String::new()], 0);
    for one in text.chars() {
        let wide = char_width(one);
        if used + wide > columns && used > 0 {
            rows.push(String::new());
            used = 0;
        }
        used += wide;
        if let Some(row) = rows.last_mut() {
            row.push(one);
        }
    }
    rows
}

/// `text` with spaces after it, up to `columns`.
pub fn pad(text: &str, columns: usize) -> String {
    let spaces = columns.saturating_sub(width(text));
    format!("{text}{:spaces$}", "")
}

/// `text` in a column of `columns`: padded, or cut to leave a gap after it.
pub fn column(text: &str, columns: usize) -> String {
    pad(&cut_end(text, columns.saturating_sub(GAP)), columns)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_characters_take_two_columns() {
        assert_eq!(width("ab"), 2);
        assert_eq!(width("漢字"), 4);
        assert_eq!(width("é…"), 2);
    }

    #[test]
    fn a_long_text_is_cut_to_the_columns_it_gets() {
        assert_eq!(cut_end("abcdef", 6), "abcdef");
        assert_eq!(cut_end("abcdef", 4), "abc…");
        // Half a wide character doesn't fit.
        assert_eq!(cut_end("漢字漢字", 6), "漢字…");
        assert_eq!(cut_end("abc", 0), "");
        assert_eq!(cut_start("src/app/config", 8), "…/config");
        assert_eq!(cut_start("abc", 0), "");
    }

    #[test]
    fn rows_keep_every_character() {
        assert_eq!(rows("abcde", 2), ["ab", "cd", "e"]);
        assert_eq!(rows("a漢b", 2), ["a", "漢", "b"]);
        assert_eq!(rows("", 2), [""]);
        // One that never fits still has its row.
        assert_eq!(rows("漢b", 1), ["漢", "b"]);
    }

    #[test]
    fn padding_counts_columns() {
        assert_eq!(pad("漢", 4), "漢  ");
        assert_eq!(pad("abcde", 4), "abcde");
    }
}
