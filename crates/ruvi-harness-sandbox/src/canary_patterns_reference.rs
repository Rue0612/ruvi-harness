//! The plain search the single-pass matcher is compared with in tests.

use super::{
    GOOGLE_API_KEY_SUFFIX_LEN, MIN_GITHUB_TOKEN_SUFFIX_LEN, MIN_LLM_KEY_SUFFIX_LEN,
    MIN_SLACK_TOKEN_SUFFIX_LEN, has_aws_suffix_at, has_valid_suffix_at, is_alnum, is_key_char,
};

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

fn has_prefixed_token(
    payload: &str,
    prefix: &str,
    min_suffix_len: usize,
    valid_char: fn(u8) -> bool,
) -> bool {
    let mut offset = 0usize;
    while let Some(pos) = payload[offset..].find(prefix) {
        let start = offset + pos + prefix.len();
        if has_valid_suffix_at(payload, start, min_suffix_len, valid_char) {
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
        if has_aws_suffix_at(payload, start) {
            return true;
        }
        offset = start;
    }
    false
}
