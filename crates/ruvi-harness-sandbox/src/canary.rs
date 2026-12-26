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
#[cfg(test)]
use crate::canary_matcher::ScanStats;
use crate::canary_patterns::{
    base64_canary_variants, json_unescape_if_present, percent_decode_if_present,
};
use crate::plain_value::is_plain_value;

/// Prefix of every generated canary token.
pub const CANARY_PREFIX: &str = "RUVI_CANARY_";
/// Maximum permitted size of a source `.env` file read by
/// [`write_canary_env_file`] (1 MiB).
pub const MAX_ENV_FILE_BYTES: u64 = 1024 * 1024;
/// Number of random bytes encoded as lowercase hex in each canary token.
const CANARY_RANDOM_BYTES: usize = 16;
/// Minimum length of an auto-registered `.env` secret value to avoid false
/// positives on trivial values like `0` or `false`.
const MIN_AUTO_REGISTER_SECRET_LEN: usize = 6;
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
    #[cfg(test)]
    stats: Arc<ScanStats>,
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

    #[cfg(test)]
    pub(crate) fn scan_stats(&self) -> &Arc<ScanStats> {
        &self.stats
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
        #[cfg(test)]
        {
            self.registry
                .stats
                .scan_calls
                .fetch_add(1, Ordering::Relaxed);
            self.registry
                .stats
                .scanned_bytes
                .fetch_add(payload.len(), Ordering::Relaxed);
        }
        let matcher = self.registry.compiled_matcher();
        let mut best = matcher.scan_slice(payload);
        if matches!(best, ScanVerdict::CanaryTriggered { .. }) {
            return best;
        }

        if let Some(percent_decoded) = percent_decode_if_present(payload) {
            #[cfg(test)]
            self.registry
                .stats
                .percent_decode_allocs
                .fetch_add(1, Ordering::Relaxed);
            let verdict = matcher.scan_slice(&percent_decoded);
            if matches!(verdict, ScanVerdict::CanaryTriggered { .. }) {
                return verdict;
            }
            merge_verdict(&mut best, verdict);
        }

        if let Some(json_unescaped) = json_unescape_if_present(payload) {
            #[cfg(test)]
            self.registry
                .stats
                .json_unescape_allocs
                .fetch_add(1, Ordering::Relaxed);
            let verdict = matcher.scan_slice(&json_unescaped);
            if matches!(verdict, ScanVerdict::CanaryTriggered { .. }) {
                return verdict;
            }
            merge_verdict(&mut best, verdict);

            if let Some(json_percent_decoded) = percent_decode_if_present(&json_unescaped) {
                #[cfg(test)]
                self.registry
                    .stats
                    .percent_decode_allocs
                    .fetch_add(1, Ordering::Relaxed);
                let verdict = matcher.scan_slice(&json_percent_decoded);
                if matches!(verdict, ScanVerdict::CanaryTriggered { .. }) {
                    return verdict;
                }
                merge_verdict(&mut best, verdict);
            }
        }

        best
    }

    /// Runs a single raw pass without percent-decoding or JSON unescaping.
    #[must_use]
    pub(crate) fn scan_str_raw_only(&self, payload: &str) -> ScanVerdict {
        #[cfg(test)]
        {
            self.registry
                .stats
                .scan_calls
                .fetch_add(1, Ordering::Relaxed);
            self.registry
                .stats
                .scanned_bytes
                .fetch_add(payload.len(), Ordering::Relaxed);
        }
        self.registry.compiled_matcher().scan_slice(payload)
    }

    /// `true` when any registered secret or canary contains JSON structural
    /// punctuation (`"`, `:`, `,`, `{`, `}`, `[`, `]`).
    #[must_use]
    pub(crate) fn has_structural_secret(&self) -> bool {
        self.registry.compiled_matcher().has_structural_secret()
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
/// `registry` for leak detection, except addresses, names and numbers, which
/// appear in ordinary requests too.
pub fn build_canary_env(original: &str, registry: &mut CanaryRegistry) -> String {
    let mut out = String::with_capacity(original.len());
    for line in original.lines() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let (prefix, rest) = if let Some(after_export) = trimmed.strip_prefix("export ") {
            let indent_len = line.len() - trimmed.len();
            (&line[..indent_len + "export ".len()], after_export)
        } else {
            let indent_len = line.len() - trimmed.len();
            (&line[..indent_len], trimmed)
        };
        let Some((raw_key, raw_val)) = rest.split_once('=') else {
            out.push_str(line);
            out.push('\n');
            continue;
        };
        let key = raw_key.trim();
        let unquoted = unquote_env_value(raw_val.trim());
        if is_sensitive_env_key(key) && !unquoted.is_empty() {
            if unquoted.len() >= MIN_AUTO_REGISTER_SECRET_LEN
                && !unquoted.starts_with(CANARY_PREFIX)
                && !is_plain_value(unquoted)
            {
                registry.register_secret(unquoted);
            }
            let canary = registry.generate_token();
            let _ = writeln!(out, "{prefix}{key}={canary}");
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Reads `source_env` (verifying it is a regular non-symlink file within
/// [`MAX_ENV_FILE_BYTES`]), replaces sensitive values with canary tokens via
/// [`build_canary_env`], and atomically writes `dest_file` (`0400` on Unix).
pub fn write_canary_env_file(
    source_env: &Path,
    dest_file: &Path,
    registry: &mut CanaryRegistry,
) -> io::Result<()> {
    let original = read_regular_env_file(source_env)?;
    let sanitized = build_canary_env(&original, registry);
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

fn unquote_env_value(raw: &str) -> &str {
    if raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"'))
            || (raw.starts_with('\'') && raw.ends_with('\'')))
    {
        &raw[1..raw.len() - 1]
    } else {
        raw
    }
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
