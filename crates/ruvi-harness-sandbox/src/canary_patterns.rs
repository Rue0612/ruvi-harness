//! High-confidence credential pattern matching and URL/base64 encoding helpers
//! for [`crate::canary::SecretScanner`] (SEC-14).

/// Minimum suffix length for `sk-ant-` and `sk-proj-` API keys.
const MIN_LLM_KEY_SUFFIX_LEN: usize = 16;
/// Minimum suffix length for GitHub tokens (`ghp_` / `github_pat_` / `gho_` /
/// `ghs_` / `ghu_` / `ghr_`).
const MIN_GITHUB_TOKEN_SUFFIX_LEN: usize = 20;
/// Minimum suffix length for Slack bot/user/app tokens (`xoxb-` / `xoxp-` /
/// `xoxa-`).
const MIN_SLACK_TOKEN_SUFFIX_LEN: usize = 20;
/// Exact suffix length for Google API keys (`AIza`).
const GOOGLE_API_KEY_SUFFIX_LEN: usize = 35;
/// Exact length of an AWS Access Key ID suffix after `AKIA` or `ASIA`.
const AWS_KEY_SUFFIX_LEN: usize = 16;
/// Minimum token length for generating shifted base64 alignment substrings
/// without false positives.
const MIN_BASE64_SHIFTED_LEN: usize = 9;
/// Base64 standard alphabet (RFC 4648 §4).
const BASE64_STANDARD: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
/// Base64 URL-safe alphabet (RFC 4648 §5).
const BASE64_URL_SAFE: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
/// GitHub OAuth/App/User/Refresh token prefixes.
const GITHUB_EXTRA_PREFIXES: &[&str] = &["gho_", "ghs_", "ghu_", "ghr_"];
/// Slack token prefixes.
const SLACK_PREFIXES: &[&str] = &["xoxb-", "xoxp-", "xoxa-"];

/// Detects high-confidence provider credentials and private keys in `payload`.
pub(crate) fn detect_secret_pattern(payload: &str) -> Option<&'static str> {
    if has_prefixed_token(payload, "sk-ant-", MIN_LLM_KEY_SUFFIX_LEN, is_key_char) {
        return Some("anthropic_key");
    }
    if has_prefixed_token(payload, "sk-proj-", MIN_LLM_KEY_SUFFIX_LEN, is_key_char) {
        return Some("openai_key");
    }
    if has_prefixed_token(payload, "ghp_", MIN_GITHUB_TOKEN_SUFFIX_LEN, |b| {
        b.is_ascii_alphanumeric()
    }) || has_prefixed_token(payload, "github_pat_", MIN_GITHUB_TOKEN_SUFFIX_LEN, |b| {
        b.is_ascii_alphanumeric() || b == b'_'
    }) {
        return Some("github_pat");
    }
    if GITHUB_EXTRA_PREFIXES
        .iter()
        .any(|prefix| has_prefixed_token(payload, prefix, MIN_GITHUB_TOKEN_SUFFIX_LEN, is_alnum))
    {
        return Some("github_token");
    }
    if SLACK_PREFIXES
        .iter()
        .any(|prefix| has_prefixed_token(payload, prefix, MIN_SLACK_TOKEN_SUFFIX_LEN, is_key_char))
    {
        return Some("slack_token");
    }
    if has_prefixed_token(payload, "AIza", GOOGLE_API_KEY_SUFFIX_LEN, is_key_char) {
        return Some("google_api_key");
    }
    if has_aws_key(payload, "AKIA") {
        return Some("aws_access_key");
    }
    if has_aws_key(payload, "ASIA") {
        return Some("aws_sts_key");
    }
    if payload.contains("-----BEGIN ") && payload.contains("PRIVATE KEY-----") {
        return Some("pem_private_key");
    }
    None
}

/// Precomputes base64 signatures (standard and URL-safe, across all three
/// 3-byte alignments for long tokens) for a registered canary token.
pub(crate) fn base64_canary_variants(token: &str) -> Vec<String> {
    let raw = token.as_bytes();
    let mut out = Vec::new();
    for alphabet in [BASE64_STANDARD, BASE64_URL_SAFE] {
        let exact = base64_encode_unpadded(raw, alphabet);
        if !exact.is_empty() && !out.contains(&exact) {
            out.push(exact);
        }
        if raw.len() >= MIN_BASE64_SHIFTED_LEN {
            for pad_prefix in [0usize, 1, 2] {
                let mut shifted = Vec::with_capacity(pad_prefix + raw.len());
                shifted.resize(pad_prefix, b'A');
                shifted.extend_from_slice(raw);
                let aligned_bytes = (shifted.len() / 3) * 3;
                let encoded = base64_encode_unpadded(&shifted[..aligned_bytes], alphabet);
                let drop_leading = match pad_prefix {
                    0 => 0,
                    1 => 2,
                    _ => 3,
                };
                if encoded.len() > drop_leading {
                    let core = encoded[drop_leading..].to_owned();
                    if !core.is_empty() && !out.contains(&core) {
                        out.push(core);
                    }
                }
            }
        }
    }
    out
}

/// Decodes URL percent-encoded `%HH` sequences in `payload` when `%` is
/// present, returning `None` on payloads without `%`.
pub(crate) fn percent_decode_if_present(payload: &str) -> Option<String> {
    let bytes = payload.as_bytes();
    if !bytes.contains(&b'%') {
        return None;
    }
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            decoded.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    Some(String::from_utf8_lossy(&decoded).into_owned())
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn base64_encode_unpadded(input: &[u8], alphabet: &[u8; 64]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = usize::from(chunk[0]);
        out.push(char::from(alphabet[b0 >> 2]));
        if chunk.len() == 1 {
            out.push(char::from(alphabet[(b0 & 0x03) << 4]));
            continue;
        }
        let b1 = usize::from(chunk[1]);
        out.push(char::from(alphabet[((b0 & 0x03) << 4) | (b1 >> 4)]));
        if chunk.len() == 2 {
            out.push(char::from(alphabet[(b1 & 0x0f) << 2]));
            continue;
        }
        let b2 = usize::from(chunk[2]);
        out.push(char::from(alphabet[((b1 & 0x0f) << 2) | (b2 >> 6)]));
        out.push(char::from(alphabet[b2 & 0x3f]));
    }
    out
}

const fn is_alnum(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
}

const fn is_key_char(byte: u8) -> bool {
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

fn has_aws_key(payload: &str, prefix: &str) -> bool {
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
