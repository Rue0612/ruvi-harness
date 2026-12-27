//! Refuses a `.env` whose password, key or token is too short for the secret
//! check to look for (ADR 0063). Which names those are is read from the name
//! itself, so ordinary short settings, such as a port, keep working.

use std::io;

use crate::env_file::{EnvEntry, MIN_WATCHED_LEN, refused};

/// Words that name a secret only when they stand alone: `BYPASS` and `MONKEY`
/// don't.
const SECRET_WORDS: &[&str] = &["KEY", "PASS", "PWD"];
/// Endings that name a secret also when joined to another word, as in
/// `PGPASSWORD`.
const SECRET_ENDINGS: &[&str] = &[
    "PASSWORD",
    "PASSWD",
    "PASSPHRASE",
    "DBPASS",
    "SECRET",
    "TOKEN",
    "CREDENTIAL",
    "CREDENTIALS",
    "APIKEY",
    "SECRETKEY",
    "ACCESSKEY",
    "PRIVATEKEY",
];
/// Last words saying that the value is a setting about a secret, not one.
const SETTING_WORDS: &[&str] = &[
    "ALG",
    "ALGORITHM",
    "COUNT",
    "DAYS",
    "ENABLED",
    "EXPIRES",
    "EXPIRY",
    "FILE",
    "HOURS",
    "ID",
    "IN",
    "LENGTH",
    "LIMIT",
    "MAX",
    "MIN",
    "MINUTES",
    "MS",
    "NAME",
    "PATH",
    "PORT",
    "SECONDS",
    "SIZE",
    "TIMEOUT",
    "TTL",
    "TYPE",
    "URL",
];
/// Values that switch something on or off, never a secret.
const SWITCH_VALUES: &[&str] = &[
    "0", "1", "true", "false", "yes", "no", "on", "off", "null", "none",
];

/// Checks every assignment of `entries`, which together hold all of `text`.
///
/// # Errors
///
/// `InvalidData` naming the line and the key of the first short secret.
pub(crate) fn refuse_short_secrets(text: &str, entries: &[EnvEntry<'_>]) -> io::Result<()> {
    let mut at = 0;
    for entry in entries {
        let source = match entry {
            EnvEntry::Other(source) => source,
            EnvEntry::Assignment(found) => {
                if names_a_secret(found.key) && found.shortest_value().is_some_and(|v| is_short(&v))
                {
                    let why = format!(
                        "sets {} to a value too short for the secret check. Use one with at least \
                         {MIN_WATCHED_LEN} characters; if a # belongs to it, put it in double quotes",
                        found.key
                    );
                    return Err(refused(text, at, &why));
                }
                found.source
            }
        };
        at += source.len();
    }
    Ok(())
}

/// Whether a secret is too short to look for, and no switch.
pub(crate) fn is_short(value: &str) -> bool {
    value.len() < MIN_WATCHED_LEN && !SWITCH_VALUES.iter().any(|s| value.eq_ignore_ascii_case(s))
}

/// Whether `key` names a password, key or token itself.
pub(crate) fn names_a_secret(key: &str) -> bool {
    let words = words(key);
    let is_setting = words
        .last()
        .is_some_and(|last| SETTING_WORDS.contains(&last.as_str()));
    !is_setting
        && words.iter().any(|word| {
            SECRET_WORDS.contains(&word.as_str())
                || SECRET_ENDINGS.iter().any(|end| word.ends_with(end))
        })
}

/// The words of a name, in upper case: `_`, `.`, `-` and a capital after a
/// small letter start a new one.
fn words(key: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut after_small = false;
    for ch in key.chars() {
        let separator = matches!(ch, '_' | '.' | '-');
        if separator || (after_small && ch.is_ascii_uppercase()) {
            words.push(String::new());
        }
        if !separator && let Some(word) = words.last_mut() {
            word.push(ch.to_ascii_uppercase());
        }
        after_small = ch.is_ascii_lowercase();
    }
    words.retain(|word| !word.is_empty());
    words
}
