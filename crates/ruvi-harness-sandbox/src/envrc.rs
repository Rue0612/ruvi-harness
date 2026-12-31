//! What the secret check looks for in a worktree's `.envrc` (ADR 0066).
//!
//! The file is a shell script, so the agent sees none of it. This only decides
//! which texts stop the agent: what can't be told apart is left hidden, and
//! only a password, key or token that is too short refuses the file. Error
//! messages name lines, never what is in them.

use std::collections::BTreeSet;
use std::io;
use std::path::Path;

use crate::canary::{CanaryRegistry, is_sensitive_env_key, read_regular_env_file};
use crate::env_file::{MIN_WATCHED_LEN, QUOTES, refused_in, watched_lines};
use crate::env_overlay::{credential_word, too_many_values};
use crate::envrc_word::{ShellWord, read_word};
use crate::short_secret::{is_short, names_a_secret};
use crate::zone_specs::WORKTREE_DOT_ENVRC;

/// Starts of the public checksums that scripts pin downloads with.
const CHECKSUM_PREFIXES: [&str; 3] = ["sha256-", "sha384-", "sha512-"];
/// How much of a value is read: values of a file written to overlap would
/// otherwise take the whole file each. What leaves with the start of a longer
/// one is still recognized.
const MAX_VALUE_BYTES: usize = 64 * 1024;
/// Characters that end a command, or open a group of them.
const COMMAND_BREAKS: [char; 6] = [';', '&', '|', '(', '<', '>'];

/// Registers in `registry` the secrets of `<worktree>/.envrc`, if it exists.
///
/// # Errors
///
/// Registers nothing when the file isn't a regular one, isn't UTF-8 or is too
/// large, a password, key or token in it is too short to look for, or it has
/// more than `max_secrets` values to look for.
pub fn watch_envrc(
    worktree: &Path,
    registry: &mut CanaryRegistry,
    max_secrets: usize,
) -> io::Result<()> {
    let script = match read_regular_env_file(&worktree.join(WORKTREE_DOT_ENVRC)) {
        Ok(script) => script,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    for text in watched_texts(&script, max_secrets)? {
        registry.register_secret(text);
    }
    Ok(())
}

/// The texts that give the secrets of `script` away.
fn watched_texts(script: &str, max_secrets: usize) -> io::Result<BTreeSet<String>> {
    let mut texts = BTreeSet::new();
    let mut found = 0;
    let mut comments = Comments::new(script);
    for (equals, _) in script.match_indices('=') {
        let name = name_before(&script[..equals]);
        if !is_sensitive_env_key(name) {
            continue;
        }
        let in_comment = comments.has(equals);
        let after = start_of(&script[equals + 1..], MAX_VALUE_BYTES);
        // An apostrophe in a comment opens nothing.
        let word = read_word(if in_comment {
            after.split('\n').next().unwrap_or_default()
        } else {
            after
        });
        if !in_comment && sets_variable(&script[..equals], name) {
            refuse_short(script, equals, name, &word)?;
        }
        found += usize::from(!word.written.is_empty());
        // Checked here too, before reading more of them.
        if found > max_secrets {
            break;
        }
        texts.extend(watched_in(&word));
    }
    texts.extend(script.split_whitespace().filter_map(credential_in));
    let found = found.max(texts.len());
    if found > max_secrets {
        return Err(too_many_values(WORKTREE_DOT_ENVRC, found, max_secrets));
    }
    Ok(texts)
}

/// The first `max` bytes of `text`, or fewer so as not to cut a character.
fn start_of(text: &str, max: usize) -> &str {
    let end = (0..=max.min(text.len()))
        .rev()
        .find(|at| text.is_char_boundary(*at));
    &text[..end.unwrap_or_default()]
}

/// The name that ends `before`, with the dashes of an option.
fn name_before(before: &str) -> &str {
    let start = before.rfind(|ch: char| !is_name_char(ch)).map_or(0, |at| {
        at + before[at..].chars().next().map_or(1, char::len_utf8)
    });
    &before[start..]
}

fn is_name_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')
}

/// Whether `name`, which ends `before`, is a word of its own and no option.
fn sets_variable(before: &str, name: &str) -> bool {
    !name.starts_with('-')
        && before[..before.len() - name.len()]
            .chars()
            .next_back()
            .is_none_or(|ch| ch.is_whitespace() || COMMAND_BREAKS.contains(&ch))
}

/// Finds the comments of a script. It goes on from where it was: reading each
/// line again for every name in it would take minutes for a file made for that.
struct Comments<'a> {
    script: &'a str,
    /// Where it is.
    at: usize,
    /// The quote that is open there.
    quote: Option<char>,
    /// The character before.
    before: char,
    in_comment: bool,
}

impl<'a> Comments<'a> {
    const fn new(script: &'a str) -> Self {
        Self {
            script,
            at: 0,
            quote: None,
            before: '\n',
            in_comment: false,
        }
    }

    /// Whether `at`, which is never before the last one asked about, is in a
    /// comment.
    fn has(&mut self, at: usize) -> bool {
        for ch in self.script[self.at..at].chars() {
            match self.quote {
                // A quote that stays open ends with its line.
                _ if ch == '\n' => (self.quote, self.in_comment) = (None, false),
                _ if self.in_comment => {}
                Some(open) if ch == open => self.quote = None,
                None if QUOTES.contains(&ch) => self.quote = Some(ch),
                None if ch == '#' => {
                    self.in_comment =
                        self.before.is_whitespace() || COMMAND_BREAKS.contains(&self.before);
                }
                Some(_) | None => {}
            }
            self.before = ch;
        }
        self.at = at;
        self.in_comment
    }
}

fn refuse_short(script: &str, at: usize, name: &str, word: &ShellWord<'_>) -> io::Result<()> {
    let too_short = names_a_secret(name)
        && word
            .known_value()
            .is_some_and(|value| !value.is_empty() && is_short(&value));
    if !too_short {
        return Ok(());
    }
    let why = format!(
        "sets {name} to a value too short for the secret check. Use one with at least \
         {MIN_WATCHED_LEN} characters"
    );
    Err(refused_in(WORKTREE_DOT_ENVRC, script, at, &why))
}

/// The texts that give a sensitive name's value away: as the shell reads it
/// and as written. A value that comes whole from elsewhere has none.
fn watched_in(word: &ShellWord<'_>) -> BTreeSet<String> {
    let Some(value) = word.value_or_default() else {
        return BTreeSet::new();
    };
    let mut texts = watched_lines(&value);
    if !word.is_expansion() {
        texts.extend(watched_lines(word.written.trim_matches(QUOTES)));
    }
    texts
}

/// The credential in a word of the script, whatever its name.
fn credential_in(word: &str) -> Option<String> {
    let parts = word.split_once('=');
    let named = parts.filter(|(name, _)| name.chars().all(is_name_char));
    if named.is_some_and(|(name, _)| is_sensitive_env_key(name)) {
        // Its value was read already.
        return None;
    }
    named
        .and_then(|(_, value)| credential_word(value))
        .or_else(|| credential_word(word))
        .filter(|text| !CHECKSUM_PREFIXES.iter().any(|sum| text.starts_with(sum)))
        .map(str::to_owned)
}

#[cfg(test)]
#[path = "envrc_tests.rs"]
mod tests;
