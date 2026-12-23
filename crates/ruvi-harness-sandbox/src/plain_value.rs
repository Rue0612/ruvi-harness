//! Tells everyday `.env` values from credentials.
//!
//! A secret seen in an outbound request stops the agent for good, so a value
//! people also write in code and prose (`http://localhost:3000`, `Ada Lovelace`,
//! `86400`) must not count as one. The agent never sees any of these values
//! either way: the canary overlay replaces them all.

use crate::canary_patterns::detect_secret_pattern;

/// Longest word, in characters, that still reads as a word or a name.
const MAX_WORD_LEN: usize = 20;
/// Most digits a plain number, date, version or address holds.
const MAX_DIGITS: usize = 12;
/// Most digits one word may end in, as in `postgres16`.
const MAX_WORD_DIGITS: usize = 2;
/// Most words one name holds; more read as a passphrase.
const MAX_NAME_WORDS: usize = 3;
/// Characters that separate the parts of an address, a version or a list.
const PART_SEPARATORS: &[char] = &['.', ',', '/', ':', '@'];
/// Characters that separate the words of a name.
const WORD_SEPARATORS: &[char] = &[' ', '-', '_'];
/// Separates a URL's scheme from the rest.
const SCHEME_SEPARATOR: &str = "://";

/// Whether `value` is an address, a name or a number rather than a credential.
/// Anything doubtful is a credential.
#[must_use]
pub(crate) fn is_plain_value(value: &str) -> bool {
    if detect_secret_pattern(value).is_some() {
        return false;
    }
    let rest = match value.split_once(SCHEME_SEPARATOR) {
        // `user:password@host` holds a credential, however plain it looks.
        Some((_, rest)) if rest.contains('@') => return false,
        Some((scheme, rest)) if scheme.bytes().all(|b| b.is_ascii_lowercase()) => rest,
        Some(_) => return false,
        None => value,
    };
    // Only one word may mix letters and digits: keys written in short groups
    // (`ab12-cd34-ef56`) have several.
    let mut mixed_words = 0usize;
    let mut digits = 0usize;
    for part in rest.split(PART_SEPARATORS) {
        let mut words = 0usize;
        for word in part.split(WORD_SEPARATORS).filter(|word| !word.is_empty()) {
            let letters = word.trim_end_matches(|c: char| c.is_ascii_digit());
            let trailing = word.len() - letters.len();
            digits += trailing;
            if letters.is_empty() {
                continue;
            }
            if trailing > MAX_WORD_DIGITS || !is_word(letters) {
                return false;
            }
            words += 1;
            mixed_words += usize::from(trailing > 0);
        }
        if words > MAX_NAME_WORDS {
            return false;
        }
    }
    mixed_words <= 1 && digits <= MAX_DIGITS
}

/// Letters only, in lower case, upper case or capitalized.
fn is_word(letters: &str) -> bool {
    if letters.chars().count() > MAX_WORD_LEN || !letters.chars().all(char::is_alphabetic) {
        return false;
    }
    let rest_lower = letters.chars().skip(1).all(|c| !c.is_uppercase());
    rest_lower || letters.chars().all(|c| !c.is_lowercase())
}

#[cfg(test)]
#[path = "plain_value_tests.rs"]
mod tests;
