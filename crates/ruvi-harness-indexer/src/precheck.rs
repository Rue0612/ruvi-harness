//! Cheap bracket-depth pre-check, run before `syn` sees a blob.
//!
//! `syn` builds its token buffer recursively and has no nesting limit, so a
//! hostile file of a million `(` would overflow the stack. This scanner
//! follows the lexer just far enough to know which brackets are real tokens:
//! it skips comments (nested block comments too), string, byte, C and raw
//! string literals, and character literals, and tells `'a'` from a lifetime
//! `'a`. It must never see *fewer* brackets than the real lexer, or nesting
//! could hide behind a fake literal; seeing more only makes it stricter.

/// Deepest bracket nesting accepted. Hand-written Rust rarely passes 20.
pub const MAX_BRACKET_DEPTH: usize = 128;

/// Raw strings allow at most this many `#` (the Rust lexer's limit).
const MAX_RAW_HASHES: usize = 255;

/// Whether every `(`, `[` and `{` token in `source` nests at most
/// [`MAX_BRACKET_DEPTH`] deep.
#[must_use]
#[cfg(test)]
pub fn within_depth(source: &[u8]) -> bool {
    outline(source).is_some()
}

/// Where items and the members of braced items can end, and where braces
/// at the top level open: offsets into the source, each sorted.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outline {
    /// Just after every `}` and `;` the scanner sees at the top level.
    pub ends: Vec<usize>,
    /// Just after every `}` and `;` one bracket deep (the members of an
    /// `impl`, `trait` or `mod`, among other things).
    pub member_ends: Vec<usize>,
    /// Just after every `{` that opens at the top level.
    pub opens: Vec<usize>,
}

/// Checks that every `(`, `[` and `{` nests at most [`MAX_BRACKET_DEPTH`]
/// deep and, when it does, returns the file's [`Outline`]. The scanner errs
/// toward more brackets, so an offset may be wrong in a file the real lexer
/// reads differently; a part cut there fails to lex or parse, and the
/// caller falls back to the whole file ([`crate::split`]).
#[must_use]
pub fn outline(source: &[u8]) -> Option<Outline> {
    let mut scanner = Scanner {
        src: source,
        pos: 0,
    };
    let mut depth = 0usize;
    let mut outline = Outline::default();
    while let Some(byte) = scanner.peek(0) {
        scanner.pos += 1;
        match byte {
            b'(' | b'[' | b'{' => {
                if depth == 0 && byte == b'{' {
                    outline.opens.push(scanner.pos);
                }
                depth += 1;
                if depth > MAX_BRACKET_DEPTH {
                    return None;
                }
            }
            b')' | b']' | b'}' => {
                depth = depth.saturating_sub(1);
                if byte == b'}' {
                    outline.end_at(depth, scanner.pos);
                }
            }
            b';' => outline.end_at(depth, scanner.pos),
            _ => {
                scanner.pos -= 1;
                scanner.skip_token();
            }
        }
    }
    Some(outline)
}

impl Outline {
    fn end_at(&mut self, depth: usize, offset: usize) {
        match depth {
            0 => self.ends.push(offset),
            1 => self.member_ends.push(offset),
            _ => {}
        }
    }
}

struct Scanner<'a> {
    src: &'a [u8],
    pos: usize,
}

impl Scanner<'_> {
    fn peek(&self, offset: usize) -> Option<u8> {
        self.src.get(self.pos + offset).copied()
    }

    /// Skips one non-bracket token, or one byte when nothing longer matches.
    fn skip_token(&mut self) {
        match (self.peek(0), self.peek(1)) {
            (Some(b'/'), Some(b'/')) => self.skip_line_comment(),
            (Some(b'/'), Some(b'*')) => self.skip_block_comment(),
            (Some(b'"'), _) => {
                self.pos += 1;
                self.skip_quoted(b'"');
            }
            (Some(b'\''), _) => self.skip_quote_or_lifetime(),
            (Some(byte), _) if is_word_byte(byte) => self.skip_word(),
            _ => self.pos += 1,
        }
    }

    fn skip_line_comment(&mut self) {
        while let Some(byte) = self.peek(0) {
            self.pos += 1;
            if byte == b'\n' {
                return;
            }
        }
    }

    fn skip_block_comment(&mut self) {
        self.pos += 2;
        let mut nesting = 1usize;
        while nesting > 0 {
            match (self.peek(0), self.peek(1)) {
                (None, _) => return,
                (Some(b'/'), Some(b'*')) => {
                    nesting += 1;
                    self.pos += 2;
                }
                (Some(b'*'), Some(b'/')) => {
                    nesting -= 1;
                    self.pos += 2;
                }
                _ => self.pos += 1,
            }
        }
    }

    /// Skips the body of a `"`- or `'`-quoted literal up to its unescaped
    /// closing quote (the opening quote is already consumed).
    fn skip_quoted(&mut self, quote: u8) {
        while let Some(byte) = self.peek(0) {
            self.pos += 1;
            if byte == b'\\' {
                self.pos += 1;
            } else if byte == quote {
                return;
            }
        }
    }

    /// `'x'`, `'\n'`, `'\u{1F600}'` and multi-byte `'é'` are characters;
    /// `'a` followed by anything but `'` is a lifetime or label.
    fn skip_quote_or_lifetime(&mut self) {
        self.pos += 1;
        match self.peek(0) {
            Some(b'\\') => self.skip_quoted(b'\''),
            Some(first) => {
                let width = utf8_width(first);
                if self.peek(width) == Some(b'\'') {
                    self.pos += width + 1;
                }
            }
            None => {}
        }
    }

    /// Skips an identifier, keyword or number, then a literal it prefixes
    /// (`b"…"`, `r#"…"#`, `br"…"`, `c"…"`, `b'x'`).
    fn skip_word(&mut self) {
        let start = self.pos;
        while self.peek(0).is_some_and(is_word_byte) {
            self.pos += 1;
        }
        let word = &self.src[start..self.pos];
        match (word, self.peek(0)) {
            (b"r" | b"br" | b"cr", Some(b'"' | b'#')) => self.skip_raw_string(),
            (b"b" | b"c", Some(b'"')) => {
                self.pos += 1;
                self.skip_quoted(b'"');
            }
            (b"b", Some(b'\'')) => {
                self.pos += 1;
                self.skip_quoted(b'\'');
            }
            _ => {}
        }
    }

    /// At the `#`s or `"` after an `r` prefix. Without a `"` after the
    /// hashes it is a raw identifier (`r#match`), left to the main loop.
    fn skip_raw_string(&mut self) {
        let mut hashes = 0;
        while self.peek(hashes) == Some(b'#') && hashes <= MAX_RAW_HASHES {
            hashes += 1;
        }
        if self.peek(hashes) != Some(b'"') {
            return;
        }
        self.pos += hashes + 1;
        while let Some(byte) = self.peek(0) {
            self.pos += 1;
            if byte == b'"' && (0..hashes).all(|i| self.peek(i) == Some(b'#')) {
                self.pos += hashes;
                return;
            }
        }
    }
}

/// Identifier, keyword and number bytes. Every non-ASCII byte counts, so a
/// Unicode identifier is one word.
const fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// Length of the UTF-8 sequence that starts with `first` (1 for stray
/// continuation bytes; the caller only uses it to look for a closing quote).
const fn utf8_width(first: u8) -> usize {
    match first {
        0xF0..=0xFF => 4,
        0xE0..=0xEF => 3,
        0xC0..=0xDF => 2,
        _ => 1,
    }
}
