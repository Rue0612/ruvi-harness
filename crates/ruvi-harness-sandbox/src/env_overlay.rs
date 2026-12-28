//! The `.env` an agent sees in place of the worktree's (ADR 0064): the same
//! names, with no value or comment of the original.
//!
//! A sensitive key shows a canary, which stops the agent when a request that
//! the proxy can read carries it. Everything else shows [`HIDDEN_VALUE`], which
//! never does: reading ordinary settings must not stop an agent.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io;

use crate::canary::{CANARY_PREFIX, CanaryRegistry, is_sensitive_env_key};
use crate::credential_shape::looks_like_credential;
use crate::env_file::{EnvAssignment, EnvEntry, MIN_WATCHED_LEN, parse_env_file};
use crate::zone_specs::WORKTREE_DOT_ENV;

/// What an agent sees in place of a comment or an ordinary value.
pub const HIDDEN_VALUE: &str = "hidden-by-ruvi-harness";
/// Punctuation around a word of a comment that isn't part of it.
const AROUND_WORDS: [char; 11] = ['"', '\'', '`', ',', ';', '(', ')', '<', '>', '[', ']'];

/// What replaces a `.env` file, and what to look for in outbound requests.
pub(crate) struct EnvOverlay<'a> {
    entries: &'a [EnvEntry<'a>],
    /// The texts that give each entry's secrets away, in the same order.
    watched: Vec<BTreeSet<String>>,
}

impl<'a> EnvOverlay<'a> {
    pub(crate) fn new(entries: &'a [EnvEntry<'a>]) -> Self {
        let watched = entries
            .iter()
            .map(|entry| match entry {
                EnvEntry::Other(comment) => watched_in_comment(comment),
                EnvEntry::Assignment(assignment) => {
                    let mut texts = watched_in_value(assignment);
                    texts.extend(watched_in_comment(assignment.comment));
                    texts
                }
            })
            .collect();
        Self { entries, watched }
    }

    /// Refuses a file with more to look for than `max_secrets`: a value that
    /// is looked for counts once for each text that gives it away, and that of
    /// a sensitive key at least once.
    pub(crate) fn check_limit(&self, max_secrets: usize) -> io::Result<()> {
        let found: usize = self
            .entries
            .iter()
            .zip(&self.watched)
            .map(|(entry, texts)| texts.len().max(usize::from(has_canary(entry))))
            .sum();
        if found <= max_secrets {
            return Ok(());
        }
        Err(too_many_values(WORKTREE_DOT_ENV, found, max_secrets))
    }

    /// Registers what to look for in `registry` and returns the text to show.
    pub(crate) fn register(self, registry: &mut CanaryRegistry) -> String {
        for text in self.watched.into_iter().flatten() {
            if !text.starts_with(CANARY_PREFIX) && text != HIDDEN_VALUE {
                registry.register_secret(text);
            }
        }
        let mut out = String::new();
        for entry in self.entries {
            match entry {
                EnvEntry::Other(blank) if comment_text(blank).is_empty() => out.push_str(blank),
                EnvEntry::Other(_) => {
                    let _ = writeln!(out, "# {HIDDEN_VALUE}");
                }
                EnvEntry::Assignment(found) => {
                    let shown = if has_canary(entry) {
                        registry.generate_token()
                    } else if found.is_empty() {
                        String::new()
                    } else {
                        HIDDEN_VALUE.to_owned()
                    };
                    let _ = writeln!(out, "{}{}={shown}", found.prefix, found.key);
                }
            }
        }
        out
    }
}

/// The error for a worktree's `file` with more to look for than `max_secrets`.
pub(crate) fn too_many_values(file: &str, found: usize, max_secrets: usize) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "the agent was not started: the worktree's {file} has {found} sensitive values, \
             counting each line of a long one and those in comments, and the secret check \
             takes {max_secrets}. Remove some from {file}, or raise \
             [plugin.ruvi-harness.config] max_env_secrets in config.toml and restart the \
             daemon."
        ),
    )
}

/// Whether the agent sees a canary in place of the entry's value.
fn has_canary(entry: &EnvEntry<'_>) -> bool {
    matches!(entry, EnvEntry::Assignment(found) if is_sensitive_env_key(found.key) && !found.is_empty())
}

/// The texts that give a value away, when its key is sensitive or it looks
/// like a credential.
fn watched_in_value(assignment: &EnvAssignment<'_>) -> BTreeSet<String> {
    let is_secret = is_sensitive_env_key(assignment.key)
        || assignment
            .values()
            .any(|value| looks_like_credential(&value));
    if is_secret {
        assignment.watched_texts()
    } else {
        BTreeSet::new()
    }
}

/// The same for a comment: an assignment that was commented out counts like
/// any other, and in free text so does each word that looks like a credential.
fn watched_in_comment(comment: &str) -> BTreeSet<String> {
    let comment = comment_text(comment);
    // Free text that isn't an assignment is no error here.
    let entries = parse_env_file(comment).unwrap_or_default();
    let [EnvEntry::Assignment(assignment)] = entries.as_slice() else {
        return credential_words(comment);
    };
    let mut texts = watched_in_value(assignment);
    texts.extend(credential_words(assignment.comment));
    texts
}

fn credential_words(text: &str) -> BTreeSet<String> {
    text.split_whitespace()
        .filter_map(credential_word)
        .map(str::to_owned)
        .collect()
}

/// `word` without the punctuation around it, when it looks like a credential.
pub(crate) fn credential_word(word: &str) -> Option<&str> {
    let word = word.trim_matches(AROUND_WORDS);
    (word.len() >= MIN_WATCHED_LEN && looks_like_credential(word)).then_some(word)
}

/// A comment without the `#`s and spaces around it; empty for a blank line.
fn comment_text(comment: &str) -> &str {
    comment
        .trim_start_matches(|ch: char| ch == '#' || ch == '\u{feff}' || ch.is_whitespace())
        .trim_end()
}

#[cfg(test)]
#[path = "env_overlay_tests.rs"]
mod tests;
