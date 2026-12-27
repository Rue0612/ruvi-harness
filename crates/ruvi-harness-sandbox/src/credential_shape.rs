//! Tells which `.env` values look like credentials, whatever their name
//! (ADR 0064).
//!
//! It only decides what stops the agent: every value is hidden from it either
//! way. So only a clear sign counts, and each check reads the text once.

use std::sync::LazyLock;

use crate::canary::{CanaryRegistry, ScanVerdict, SecretScanner};
use crate::short_secret::names_a_secret;

/// Separates an address's scheme from the rest.
const SCHEME_SEPARATOR: &str = "://";
/// Letters and digits of one word that must read as random for it to count.
const MIN_RANDOM_CHARS: usize = 12;
/// Longest run of letters that still reads as a word.
const MAX_WORD_LEN: usize = 20;
/// Shortest part of a `camelCase` name that reads as a word: random text often
/// has shorter ones.
const MIN_CAMEL_LEN: usize = 4;
/// Shortest word that may end in a number, as in `postgres16`.
const MIN_NUMBERED_LEN: usize = 3;
/// Most digits a word may end in.
const MAX_WORD_DIGITS: usize = 2;
/// Most digits of a plain number, such as a phone or a time in milliseconds.
const MAX_NUMBER_LEN: usize = 15;

/// Finds only the known token formats.
static KNOWN_FORMATS: LazyLock<CanaryRegistry> = LazyLock::new(CanaryRegistry::new);

/// Whether `text` holds a known token format, an address with a password, a
/// setting that names a secret, or long random text.
pub(crate) fn looks_like_credential(text: &str) -> bool {
    SecretScanner::new(&KNOWN_FORMATS).scan_str(text) != ScanVerdict::Clean
        || text
            .split_whitespace()
            .any(|word| has_address_password(word) || sets_a_secret(word) || is_random(word))
}

/// `scheme://user:password@host`. The password may hold a `/` or an `@`.
fn has_address_password(word: &str) -> bool {
    word.split_once(SCHEME_SEPARATOR).is_some_and(|(_, rest)| {
        matches!((rest.find(':'), rest.rfind('@')), (Some(colon), Some(at)) if colon + 1 < at)
    })
}

/// `Password=text`, as in a connection string or an address's query.
fn sets_a_secret(word: &str) -> bool {
    let mut parts = word.split('=');
    let mut before = parts.next().unwrap_or_default();
    parts.any(|after| {
        let name = before
            .rsplit(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '_' | '.' | '-'))
            .next()
            .unwrap_or_default();
        before = after;
        !after.is_empty() && !after.starts_with([';', '&', ',']) && names_a_secret(name)
    })
}

/// Whether enough of `word` is neither a word nor a number.
fn is_random(word: &str) -> bool {
    let random: usize = word
        .split(|ch: char| !ch.is_alphanumeric())
        .map(random_chars)
        .sum();
    random >= MIN_RANDOM_CHARS
}

/// The letters and digits of `run` that don't read as words or a number.
fn random_chars(run: &str) -> usize {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut after_small = false;
    for (at, ch) in run.char_indices() {
        if after_small && ch.is_uppercase() {
            parts.push(&run[start..at]);
            start = at;
        }
        after_small = ch.is_lowercase();
    }
    parts.push(&run[start..]);
    let min_len = if parts.len() > 1 { MIN_CAMEL_LEN } else { 1 };
    parts
        .into_iter()
        .filter(|part| !is_plain(part, min_len))
        .map(|part| part.chars().count())
        .sum()
}

/// Whether `part` is a number, or a word of at least `min_len` letters that
/// may end in a short number.
fn is_plain(part: &str, min_len: usize) -> bool {
    let letters = part.trim_end_matches(|ch: char| ch.is_ascii_digit());
    let digits = part.len() - letters.len();
    if letters.is_empty() {
        return digits <= MAX_NUMBER_LEN;
    }
    let min_len = if digits > 0 {
        min_len.max(MIN_NUMBERED_LEN)
    } else {
        min_len
    };
    let one_case = letters.chars().skip(1).all(|ch| !ch.is_uppercase())
        || letters.chars().all(|ch| !ch.is_lowercase());
    digits <= MAX_WORD_DIGITS
        && one_case
        && letters.chars().all(char::is_alphabetic)
        && (min_len..=MAX_WORD_LEN).contains(&letters.chars().count())
}

#[cfg(test)]
#[path = "credential_shape_tests.rs"]
mod tests;
