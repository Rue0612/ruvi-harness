//! Canary token generation, `.env` honeypot substitution, and outbound secret
//! scanning (Ruvi ADR 0015).
//!
//! Zone C console commands never see real `.env` secrets: sensitive keys are
//! replaced in a read-only overlay with high-entropy canary tokens (`RUVI_CANARY_*`),
//! while any real secret values are registered in [`CanaryRegistry`] so the
//! egress scanner immediately catches exfiltration attempts.

use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::canary_matcher::CompiledMatcher;
use crate::canary_patterns::{
    base64_canary_variants, json_unescape_if_present, percent_decode_if_present,
};
use crate::env_file::{EnvEntry, parse_env_file};
use crate::short_secret::refuse_short_secrets;

/// Prefix of every generated canary token.
pub const CANARY_PREFIX: &str = "RUVI_CANARY_";
/// Maximum permitted size of a source `.env` file read by
/// [`write_canary_env_file`] (1 MiB).
pub const MAX_ENV_FILE_BYTES: u64 = 1024 * 1024;
/// Number of random bytes encoded as lowercase hex in each canary token.
const CANARY_RANDOM_BYTES: usize = 16;
/// Maximum attempts to allocate an exclusive temporary file name.
const MAX_TEMP_ATTEMPTS: usize = 32;
/// Read-only permissions on generated canary `.env` overlay files.
#[cfg(unix)]
const CANARY_FILE_MODE: u32 = 0o400;
/// Temporary permissions while writing a canary `.env` before renaming.
#[cfg(unix)]
const TEMP_FILE_MODE: u32 = 0o600;

/// Environment variable name fragments treated as sensitive secrets.
const SENSITIVE_KEY_MARKERS: &[&str] = &[
    "KEY",
    "SECRET",
    "TOKEN",
    "PASS",
    "PWD",
    "AUTH",
    "CREDENTIAL",
    "DSN",
    "COOKIE",
    "PRIVATE",
    "SIGNING",
    "API",
];

static FALLBACK_COUNTER: AtomicU64 = AtomicU64::new(1);
static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Tracks active honeypot canary tokens and known real secret values.
#[derive(Clone, Default)]
pub struct CanaryRegistry {
    canaries: BTreeSet<String>,
    encoded_canaries: BTreeMap<String, Vec<String>>,
    secrets: BTreeSet<String>,
    matcher: OnceLock<Arc<CompiledMatcher>>,
}

impl fmt::Debug for CanaryRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CanaryRegistry")
            .field("canaries_count", &self.canaries.len())
            .field("secrets_count", &self.secrets.len())
            .finish_non_exhaustive()
    }
}

impl CanaryRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Generates a fresh `RUVI_CANARY_<hex>` token, records it, and returns it.
    pub fn generate_token(&mut self) -> String {
        let bytes = random_bytes();
        let mut token = String::with_capacity(CANARY_PREFIX.len() + CANARY_RANDOM_BYTES * 2);
        token.push_str(CANARY_PREFIX);
        for byte in bytes {
            let _ = write!(token, "{byte:02x}");
        }
        self.record_canary(token.clone());
        token
    }

    /// Registers an externally supplied canary token.
    pub fn register_canary(&mut self, token: impl Into<String>) {
        let token = token.into();
        if !token.is_empty() {
            self.record_canary(token);
        }
    }

    fn record_canary(&mut self, token: String) {
        let variants = base64_canary_variants(&token);
        self.encoded_canaries.insert(token.clone(), variants);
        self.canaries.insert(token);
        self.matcher.take();
    }

    /// Registers a known real secret value for exfiltration detection.
    pub fn register_secret(&mut self, secret: impl Into<String>) {
        let secret = secret.into();
        if !secret.is_empty() {
            self.secrets.insert(secret);
            self.matcher.take();
        }
    }

    /// All registered canary tokens.
    #[must_use]
    pub fn tokens(&self) -> &BTreeSet<String> {
        &self.canaries
    }

    fn compiled_matcher(&self) -> &Arc<CompiledMatcher> {
        self.matcher.get_or_init(|| {
            Arc::new(CompiledMatcher::compile(
                &self.canaries,
                &self.encoded_canaries,
                &self.secrets,
            ))
        })
    }
}

/// Outcome of scanning an outbound payload or command output for leaks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanVerdict {
    /// No canary token, registered secret, or high-confidence credential found.
    Clean,
    /// A honeypot canary token was observed (triggers immediate kill-switch).
    CanaryTriggered {
        /// Exact canary token detected.
        token: String,
    },
    /// A registered real secret value was observed.
    RegisteredSecret,
    /// A high-confidence credential pattern was observed.
    SecretPattern {
        /// Static identifier of the matched secret class.
        kind: &'static str,
    },
}

/// Scans payloads against a [`CanaryRegistry`] and high-confidence secret
/// patterns without pulling in regex dependencies.
#[derive(Clone, Debug)]
pub struct SecretScanner<'a> {
    registry: &'a CanaryRegistry,
}

impl<'a> SecretScanner<'a> {
    /// Creates a scanner backed by `registry`.
    #[must_use]
    pub const fn new(registry: &'a CanaryRegistry) -> Self {
        Self { registry }
    }

    /// Scans UTF-8 text in priority order: canary -> registered secret -> pattern.
    ///
    /// Detects raw, JSON-escaped, URL percent-encoded, and base64-encoded
    /// (standard and URL-safe) canary tokens as well as JSON-escaped and URL
    /// percent-encoded registered secrets and credential patterns.
    #[must_use]
    pub fn scan_str(&self, payload: &str) -> ScanVerdict {
        let matcher = self.registry.compiled_matcher();
        let mut best = matcher.scan_slice(payload);
        if matches!(best, ScanVerdict::CanaryTriggered { .. }) {
            return best;
        }

        if let Some(percent_decoded) = percent_decode_if_present(payload) {
            let verdict = matcher.scan_slice(&percent_decoded);
            if matches!(verdict, ScanVerdict::CanaryTriggered { .. }) {
                return verdict;
            }
            merge_verdict(&mut best, verdict);
        }

        if let Some(json_unescaped) = json_unescape_if_present(payload) {
            let verdict = matcher.scan_slice(&json_unescaped);
            if matches!(verdict, ScanVerdict::CanaryTriggered { .. }) {
                return verdict;
            }
            merge_verdict(&mut best, verdict);

            if let Some(json_percent_decoded) = percent_decode_if_present(&json_unescaped) {
                let verdict = matcher.scan_slice(&json_percent_decoded);
                if matches!(verdict, ScanVerdict::CanaryTriggered { .. }) {
                    return verdict;
                }
                merge_verdict(&mut best, verdict);
            }
        }

        best
    }

    /// Scans arbitrary bytes by lossily decoding UTF-8 slices.
    #[must_use]
    pub fn scan_bytes(&self, payload: &[u8]) -> ScanVerdict {
        self.scan_str(&String::from_utf8_lossy(payload))
    }
}

/// Merges a later candidate's non-canary verdict into `best`, preserving exact
/// precedence (`RegisteredSecret` > earlier candidate's `SecretPattern` > `Clean`).
fn merge_verdict(best: &mut ScanVerdict, candidate: ScanVerdict) {
    match (&*best, candidate) {
        (ScanVerdict::Clean, other) => *best = other,
        (ScanVerdict::SecretPattern { .. }, ScanVerdict::RegisteredSecret) => {
            *best = ScanVerdict::RegisteredSecret;
        }
        _ => {}
    }
}

/// Returns `true` when an environment variable name looks like a credential.
#[must_use]
pub fn is_sensitive_env_key(key: &str) -> bool {
    let upper = key.trim().to_ascii_uppercase();
    SENSITIVE_KEY_MARKERS
        .iter()
        .any(|marker| upper.contains(marker))
}

/// Rewrites `.env` contents replacing sensitive variable values with freshly
/// generated canary tokens while preserving comments, blank lines, and
/// non-sensitive configuration keys. Real secret values are registered in
/// `registry` for leak detection, whatever they look like: an address, a name
/// or a number stops the agent too.
///
/// # Errors
///
/// Registers nothing and names the line when the file can't be read with
/// certainty, or a password, key or token in it is too short to look for.
pub fn build_canary_env(original: &str, registry: &mut CanaryRegistry) -> io::Result<String> {
    let entries = parse_env_file(original)?;
    refuse_short_secrets(original, &entries)?;
    Ok(replace_sensitive(&entries, registry))
}

fn replace_sensitive(entries: &[EnvEntry<'_>], registry: &mut CanaryRegistry) -> String {
    let mut out = String::new();
    for entry in entries {
        let assignment = match entry {
            EnvEntry::Other(source) => {
                out.push_str(source);
                continue;
            }
            EnvEntry::Assignment(assignment) => assignment,
        };
        if !is_sensitive_env_key(assignment.key) {
            out.push_str(assignment.source);
            continue;
        }
        let canary = if assignment.is_empty() {
            String::new()
        } else {
            for text in assignment.watched_texts() {
                if !text.starts_with(CANARY_PREFIX) {
                    registry.register_secret(text);
                }
            }
            registry.generate_token()
        };
        let _ = writeln!(out, "{}{}={canary}", assignment.prefix, assignment.key);
    }
    out
}

/// Refuses a file with more to look for than `max_secrets`: a sensitive value
/// counts once for each text that gives it away, and at least once.
fn check_secret_limit(entries: &[EnvEntry<'_>], max_secrets: usize) -> io::Result<()> {
    let found: usize = entries
        .iter()
        .filter_map(|entry| match entry {
            EnvEntry::Assignment(found) if is_sensitive_env_key(found.key) => Some(found),
            _ => None,
        })
        .filter(|assignment| !assignment.is_empty())
        .map(|assignment| assignment.watched_texts().len().max(1))
        .sum();
    if found <= max_secrets {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "the agent was not started: the worktree's .env has {found} sensitive values, counting \
             each line of a long one, and the secret check takes {max_secrets}. Remove keys from \
             .env, or raise [plugin.ruvi-harness.config] max_env_secrets in config.toml and \
             restart the daemon."
        ),
    ))
}

/// Reads `source_env` (verifying it is a regular non-symlink file within
/// [`MAX_ENV_FILE_BYTES`]), replaces sensitive values with canary tokens via
/// [`build_canary_env`], and atomically writes `dest_file` (`0400` on Unix).
///
/// Fails, registering nothing, when the file can't be read with certainty, a
/// password, key or token in it is too short to look for, or it has more than
/// `max_secrets` sensitive values, counting each line of a long one: the secret
/// check's memory grows with each.
pub fn write_canary_env_file(
    source_env: &Path,
    dest_file: &Path,
    registry: &mut CanaryRegistry,
    max_secrets: usize,
) -> io::Result<()> {
    let original = read_regular_env_file(source_env)?;
    let entries = parse_env_file(&original)?;
    refuse_short_secrets(&original, &entries)?;
    check_secret_limit(&entries, max_secrets)?;
    let sanitized = replace_sensitive(&entries, registry);
    let parent = dest_file.parent().unwrap_or_else(|| Path::new("."));
    let file_name = dest_file.file_name().map_or_else(
        || "canary.env".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    let tmp_path = write_exclusive_readonly_temp(parent, &file_name, sanitized.as_bytes())?;
    if let Err(err) = fs::rename(&tmp_path, dest_file) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

fn read_regular_env_file(source_env: &Path) -> io::Result<String> {
    let meta = fs::symlink_metadata(source_env)?;
    if !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "canary source .env must be a regular non-symlink file",
        ));
    }
    if meta.len() > MAX_ENV_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "canary source .env exceeds maximum allowed size",
        ));
    }
    let file = fs::File::open(source_env)?;
    let mut raw = Vec::new();
    let limit = MAX_ENV_FILE_BYTES.saturating_add(1);
    file.take(limit).read_to_end(&mut raw)?;
    if u64::try_from(raw.len()).unwrap_or(u64::MAX) > MAX_ENV_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "canary source .env exceeds maximum allowed size",
        ));
    }
    String::from_utf8(raw).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

fn write_exclusive_readonly_temp(
    parent: &Path,
    file_name: &str,
    bytes: &[u8],
) -> io::Result<PathBuf> {
    use std::io::Write;

    let mut opened = None;
    for _ in 0..MAX_TEMP_ATTEMPTS {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(TEMP_FILE_MODE);
        }
        match opts.open(&tmp_path) {
            Ok(file) => {
                opened = Some((tmp_path, file));
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    let (tmp_path, mut file) = opened.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate unique temporary canary file",
        )
    })?;
    let write_res = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(CANARY_FILE_MODE))?;
        }
        Ok(())
    })();
    if let Err(err) = write_res {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(tmp_path)
}

fn random_bytes() -> [u8; CANARY_RANDOM_BYTES] {
    let mut buf = [0u8; CANARY_RANDOM_BYTES];
    #[cfg(unix)]
    {
        if let Ok(mut file) = fs::File::open("/dev/urandom")
            && file.read_exact(&mut buf).is_ok()
        {
            return buf;
        }
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = FALLBACK_COUNTER.fetch_add(1, Ordering::Relaxed);
    let (chunks, _) = buf.as_chunks_mut::<8>();
    for (i, chunk) in chunks.iter_mut().enumerate() {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u128(now);
        hasher.write_u64(seq);
        hasher.write_u32(std::process::id());
        hasher.write_usize(i);
        *chunk = hasher.finish().to_le_bytes();
    }
    buf
}

#[cfg(test)]
#[path = "canary_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "canary_diff_tests.rs"]
mod diff_tests;
