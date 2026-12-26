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

/// Fixed credential prefix rules indexed in the single-pass Aho-Corasick
/// automaton, ordered by [`detect_secret_pattern`] precedence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PatternRule {
    /// `sk-ant-` prefix (`anthropic_key`).
    AnthropicKey,
    /// `sk-proj-` prefix (`openai_key`).
    OpenAiKey,
    /// `ghp_` prefix (`github_pat`).
    GithubPatClassic,
    /// `github_pat_` prefix (`github_pat`).
    GithubPatFineGrained,
    /// `gho_` / `ghs_` / `ghu_` / `ghr_` prefix (`github_token`).
    GithubToken,
    /// `xoxb-` / `xoxp-` / `xoxa-` prefix (`slack_token`).
    SlackToken,
    /// `AIza` prefix (`google_api_key`).
    GoogleApiKey,
    /// `AKIA` prefix (`aws_access_key`).
    AwsAccessKey,
    /// `ASIA` prefix (`aws_sts_key`).
    AwsStsKey,
    /// `-----BEGIN ` marker for PEM private keys.
    PemBegin,
    /// `PRIVATE KEY-----` marker for PEM private keys.
    PemPrivateKeyEnd,
}

impl PatternRule {
    /// Precedence rank matching [`detect_secret_pattern`] (lower wins).
    pub(crate) const fn rank(self) -> u8 {
        match self {
            Self::AnthropicKey => 0,
            Self::OpenAiKey => 1,
            Self::GithubPatClassic | Self::GithubPatFineGrained => 2,
            Self::GithubToken => 3,
            Self::SlackToken => 4,
            Self::GoogleApiKey => 5,
            Self::AwsAccessKey => 6,
            Self::AwsStsKey => 7,
            Self::PemBegin | Self::PemPrivateKeyEnd => 8,
        }
    }

    /// Static secret class name returned in `ScanVerdict::SecretPattern`.
    pub(crate) const fn kind(self) -> &'static str {
        match self {
            Self::AnthropicKey => "anthropic_key",
            Self::OpenAiKey => "openai_key",
            Self::GithubPatClassic | Self::GithubPatFineGrained => "github_pat",
            Self::GithubToken => "github_token",
            Self::SlackToken => "slack_token",
            Self::GoogleApiKey => "google_api_key",
            Self::AwsAccessKey => "aws_access_key",
            Self::AwsStsKey => "aws_sts_key",
            Self::PemBegin | Self::PemPrivateKeyEnd => "pem_private_key",
        }
    }

    /// Validates the credential suffix immediately following a prefix match at
    /// `suffix_start` in O(1) bounded time (without rescanning `payload`).
    pub(crate) fn matches_suffix_at(self, payload: &str, suffix_start: usize) -> bool {
        match self {
            Self::AnthropicKey | Self::OpenAiKey => {
                has_valid_suffix_at(payload, suffix_start, MIN_LLM_KEY_SUFFIX_LEN, is_key_char)
            }
            Self::GithubPatClassic | Self::GithubToken => {
                has_valid_suffix_at(payload, suffix_start, MIN_GITHUB_TOKEN_SUFFIX_LEN, is_alnum)
            }
            Self::GithubPatFineGrained => has_valid_suffix_at(
                payload,
                suffix_start,
                MIN_GITHUB_TOKEN_SUFFIX_LEN,
                is_alnum_or_underscore,
            ),
            Self::SlackToken => has_valid_suffix_at(
                payload,
                suffix_start,
                MIN_SLACK_TOKEN_SUFFIX_LEN,
                is_key_char,
            ),
            Self::GoogleApiKey => has_valid_suffix_at(
                payload,
                suffix_start,
                GOOGLE_API_KEY_SUFFIX_LEN,
                is_key_char,
            ),
            Self::AwsAccessKey | Self::AwsStsKey => has_aws_suffix_at(payload, suffix_start),
            Self::PemBegin | Self::PemPrivateKeyEnd => false,
        }
    }
}

/// All 15 fixed credential prefixes plus the `PRIVATE KEY-----` PEM marker
/// indexed in the single-pass Aho-Corasick automaton.
pub(crate) const FIXED_PATTERN_RULES: &[(&str, PatternRule)] = &[
    ("sk-ant-", PatternRule::AnthropicKey),
    ("sk-proj-", PatternRule::OpenAiKey),
    ("ghp_", PatternRule::GithubPatClassic),
    ("github_pat_", PatternRule::GithubPatFineGrained),
    ("gho_", PatternRule::GithubToken),
    ("ghs_", PatternRule::GithubToken),
    ("ghu_", PatternRule::GithubToken),
    ("ghr_", PatternRule::GithubToken),
    ("xoxb-", PatternRule::SlackToken),
    ("xoxp-", PatternRule::SlackToken),
    ("xoxa-", PatternRule::SlackToken),
    ("AIza", PatternRule::GoogleApiKey),
    ("AKIA", PatternRule::AwsAccessKey),
    ("ASIA", PatternRule::AwsStsKey),
    ("-----BEGIN ", PatternRule::PemBegin),
    ("PRIVATE KEY-----", PatternRule::PemPrivateKeyEnd),
];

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

/// Decodes URL percent-encoded `%HH` sequences in `payload` when at least one
/// valid `%HH` sequence is present, returning `None` with zero allocations
/// otherwise.
pub(crate) fn percent_decode_if_present(payload: &str) -> Option<String> {
    let bytes = payload.as_bytes();
    let first = find_first_percent_escape(bytes)?;
    let mut decoded = Vec::with_capacity(bytes.len());
    decoded.extend_from_slice(&bytes[..first]);
    let mut i = first;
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

fn find_first_percent_escape(bytes: &[u8]) -> Option<usize> {
    let mut i = 0usize;
    while i < bytes.len() {
        let rel = bytes[i..].iter().position(|&b| b == b'%')?;
        let pos = i + rel;
        if pos + 2 < bytes.len()
            && hex_nibble(bytes[pos + 1]).is_some()
            && hex_nibble(bytes[pos + 2]).is_some()
        {
            return Some(pos);
        }
        i = pos + 1;
    }
    None
}

/// Decodes JSON string escape sequences (`\uXXXX` including UTF-16 surrogate
/// pairs, `\"`, `\\`, `\/`, `\b`, `\f`, `\n`, `\r`, `\t`) when at least one
/// valid escape sequence is present, returning `None` with zero allocations
/// otherwise.
///
/// Malformed `\uXXXX` sequences and unknown escapes are preserved literally
/// without panicking; unpaired UTF-16 surrogates decode to
/// [`char::REPLACEMENT_CHARACTER`] so subsequent escapes still decode.
pub(crate) fn json_unescape_if_present(payload: &str) -> Option<String> {
    let bytes = payload.as_bytes();
    let mut out: Option<String> = None;
    let mut i = 0usize;
    let mut chunk_start = 0usize;
    while i < bytes.len() {
        let Some(rel) = bytes[i..].iter().position(|&b| b == b'\\') else {
            break;
        };
        i += rel;
        if i + 1 >= bytes.len() {
            break;
        }
        let decoded = match bytes[i + 1] {
            b'"' => Some(('"', 2usize)),
            b'\\' => Some(('\\', 2)),
            b'/' => Some(('/', 2)),
            b'b' => Some(('\u{0008}', 2)),
            b'f' => Some(('\u{000C}', 2)),
            b'n' => Some(('\n', 2)),
            b'r' => Some(('\r', 2)),
            b't' => Some(('\t', 2)),
            b'u' => decode_json_unicode_escape(bytes, i),
            _ => None,
        };
        if let Some((ch, consumed)) = decoded {
            let buf = out.get_or_insert_with(|| String::with_capacity(payload.len()));
            buf.push_str(&payload[chunk_start..i]);
            buf.push(ch);
            i += consumed;
            chunk_start = i;
        } else {
            i += 1;
        }
    }
    out.map(|mut buf| {
        buf.push_str(&payload[chunk_start..]);
        buf
    })
}

fn parse_hex4(bytes: &[u8], start: usize) -> Option<u16> {
    let slice = bytes.get(start..start + 4)?;
    let h0 = u16::from(hex_nibble(slice[0])?);
    let h1 = u16::from(hex_nibble(slice[1])?);
    let h2 = u16::from(hex_nibble(slice[2])?);
    let h3 = u16::from(hex_nibble(slice[3])?);
    Some((h0 << 12) | (h1 << 8) | (h2 << 4) | h3)
}

fn decode_json_unicode_escape(bytes: &[u8], start: usize) -> Option<(char, usize)> {
    let first = parse_hex4(bytes, start + 2)?;
    if (0xD800..=0xDBFF).contains(&first) {
        if bytes.get(start + 6..start + 8) == Some(b"\\u")
            && let Some(second) = parse_hex4(bytes, start + 8)
            && (0xDC00..=0xDFFF).contains(&second)
        {
            let codepoint =
                0x10000 + ((u32::from(first - 0xD800) << 10) | u32::from(second - 0xDC00));
            if let Some(ch) = char::from_u32(codepoint) {
                return Some((ch, 12));
            }
        }
        return Some((char::REPLACEMENT_CHARACTER, 6));
    }
    let ch = char::from_u32(u32::from(first)).unwrap_or(char::REPLACEMENT_CHARACTER);
    Some((ch, 6))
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

const fn is_alnum_or_underscore(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

const fn is_key_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn has_valid_suffix_at(
    payload: &str,
    suffix_start: usize,
    min_suffix_len: usize,
    valid_char: fn(u8) -> bool,
) -> bool {
    payload.as_bytes()[suffix_start..]
        .iter()
        .take(min_suffix_len)
        .take_while(|&&b| valid_char(b))
        .count()
        == min_suffix_len
}

fn has_aws_suffix_at(payload: &str, suffix_start: usize) -> bool {
    payload.as_bytes()[suffix_start..]
        .iter()
        .take(AWS_KEY_SUFFIX_LEN + 1)
        .take_while(|&&b| b.is_ascii_uppercase() || b.is_ascii_digit())
        .count()
        == AWS_KEY_SUFFIX_LEN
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
