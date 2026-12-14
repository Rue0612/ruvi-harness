//! Canary token generation, `.env` honeypot substitution, and outbound secret
//! scanning (Ruvi ADR 0015).
//!
//! Zone C console commands never see real `.env` secrets: sensitive keys are
//! replaced in a read-only overlay with high-entropy canary tokens (`RUVI_CANARY_*`),
//! while any real secret values are registered in [`CanaryRegistry`] so the
//! egress scanner immediately catches exfiltration attempts.

use std::collections::BTreeSet;
use std::collections::hash_map::RandomState;
use std::fmt::Write as _;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Prefix of every generated canary token.
pub const CANARY_PREFIX: &str = "RUVI_CANARY_";
/// Number of random bytes encoded as lowercase hex in each canary token.
const CANARY_RANDOM_BYTES: usize = 16;
/// Minimum length of an auto-registered `.env` secret value to avoid false
/// positives on trivial values like `0` or `false`.
const MIN_AUTO_REGISTER_SECRET_LEN: usize = 6;
/// Minimum suffix length for `sk-ant-` and `sk-proj-` API keys.
const MIN_LLM_KEY_SUFFIX_LEN: usize = 16;
/// Minimum suffix length for GitHub PAT tokens (`ghp_` / `github_pat_`).
const MIN_GITHUB_PAT_SUFFIX_LEN: usize = 20;
/// Exact length of an AWS Access Key ID suffix after `AKIA`.
const AWS_KEY_SUFFIX_LEN: usize = 16;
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

/// Tracks active honeypot canary tokens and known real secret values.
#[derive(Clone, Debug, Default)]
pub struct CanaryRegistry {
    canaries: BTreeSet<String>,
    secrets: BTreeSet<String>,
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
        self.canaries.insert(token.clone());
        token
    }

    /// Registers an externally supplied canary token.
    pub fn register_canary(&mut self, token: impl Into<String>) {
        let token = token.into();
        if !token.is_empty() {
            self.canaries.insert(token);
        }
    }

    /// Registers a known real secret value for exfiltration detection.
    pub fn register_secret(&mut self, secret: impl Into<String>) {
        let secret = secret.into();
        if !secret.is_empty() {
            self.secrets.insert(secret);
        }
    }

    /// All registered canary tokens.
    #[must_use]
    pub fn tokens(&self) -> &BTreeSet<String> {
        &self.canaries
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
    #[must_use]
    pub fn scan_str(&self, payload: &str) -> ScanVerdict {
        for token in &self.registry.canaries {
            if payload.contains(token.as_str()) {
                return ScanVerdict::CanaryTriggered {
                    token: token.clone(),
                };
            }
        }
        for secret in &self.registry.secrets {
            if payload.contains(secret.as_str()) {
                return ScanVerdict::RegisteredSecret;
            }
        }
        if let Some(kind) = detect_secret_pattern(payload) {
            return ScanVerdict::SecretPattern { kind };
        }
        ScanVerdict::Clean
    }

    /// Scans arbitrary bytes by lossily decoding UTF-8 slices.
    #[must_use]
    pub fn scan_bytes(&self, payload: &[u8]) -> ScanVerdict {
        self.scan_str(&String::from_utf8_lossy(payload))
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
/// `registry` for leak detection.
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

/// Reads `source_env`, replaces sensitive values with canary tokens via
/// [`build_canary_env`], and atomically writes `dest_file` (`0400` on Unix).
pub fn write_canary_env_file(
    source_env: &Path,
    dest_file: &Path,
    registry: &mut CanaryRegistry,
) -> io::Result<()> {
    let original = fs::read_to_string(source_env)?;
    let sanitized = build_canary_env(&original, registry);
    let parent = dest_file.parent().unwrap_or_else(|| Path::new("."));
    let file_name = dest_file.file_name().map_or_else(
        || "canary.env".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    let tmp_path = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    write_readonly_file(&tmp_path, sanitized.as_bytes())?;
    fs::rename(&tmp_path, dest_file)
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

fn write_readonly_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(TEMP_FILE_MODE);
    }
    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(CANARY_FILE_MODE))?;
    }
    Ok(())
}

fn detect_secret_pattern(payload: &str) -> Option<&'static str> {
    if has_prefixed_token(payload, "sk-ant-", MIN_LLM_KEY_SUFFIX_LEN, is_key_char) {
        return Some("anthropic_key");
    }
    if has_prefixed_token(payload, "sk-proj-", MIN_LLM_KEY_SUFFIX_LEN, is_key_char) {
        return Some("openai_key");
    }
    if has_prefixed_token(payload, "ghp_", MIN_GITHUB_PAT_SUFFIX_LEN, |b| {
        b.is_ascii_alphanumeric()
    }) || has_prefixed_token(payload, "github_pat_", MIN_GITHUB_PAT_SUFFIX_LEN, |b| {
        b.is_ascii_alphanumeric() || b == b'_'
    }) {
        return Some("github_pat");
    }
    if has_aws_access_key(payload) {
        return Some("aws_access_key");
    }
    if payload.contains("-----BEGIN ") && payload.contains("PRIVATE KEY-----") {
        return Some("pem_private_key");
    }
    None
}

fn is_key_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn has_prefixed_token(
    payload: &str,
    prefix: &str,
    min_suffix_len: usize,
    valid_char: fn(u8) -> bool,
) -> bool {
    let mut offset = 0usize;
    while let Some(pos) = payload[offset..].find(prefix) {
        let start = offset + pos + prefix.len();
        let suffix_len = payload.as_bytes()[start..]
            .iter()
            .take_while(|&&b| valid_char(b))
            .count();
        if suffix_len >= min_suffix_len {
            return true;
        }
        offset = start;
    }
    false
}

fn has_aws_access_key(payload: &str) -> bool {
    let prefix = "AKIA";
    let mut offset = 0usize;
    while let Some(pos) = payload[offset..].find(prefix) {
        let start = offset + pos + prefix.len();
        let bytes = &payload.as_bytes()[start..];
        let run_len = bytes
            .iter()
            .take_while(|&&b| b.is_ascii_uppercase() || b.is_ascii_digit())
            .count();
        if run_len == AWS_KEY_SUFFIX_LEN {
            return true;
        }
        offset = start;
    }
    false
}

fn random_bytes() -> [u8; CANARY_RANDOM_BYTES] {
    let mut buf = [0u8; CANARY_RANDOM_BYTES];
    #[cfg(unix)]
    {
        use std::io::Read;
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
