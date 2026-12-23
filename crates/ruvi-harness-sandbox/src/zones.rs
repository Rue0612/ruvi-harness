//! Zero-trust security zones, console tiers, and strict egress host validation
//! (Ruvi ADR 0015).

use std::fmt;
use std::net::IpAddr;

/// Maximum DNS hostname length per RFC 1035.
pub const MAX_HOSTNAME_LEN: usize = 253;
/// Maximum single DNS label length per RFC 1035.
pub const MAX_LABEL_LEN: usize = 63;

/// Isolation zone in the three-zone zero-trust model (ADR 0015).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Zone {
    /// Zone A: agents and drivers under top-level `bwrap --unshare-all`
    /// (without `--share-net`) + Landlock, bridged only to `proxy.sock`.
    Agent,
    /// Zone B: `ruvi-harnessd` user supervisor daemon (Trusted Computing Base).
    Supervisor,
    /// Zone C: per-command offline console sandbox (zero network, zero secrets,
    /// fresh PID/IPC namespaces, canary `.env`).
    Console,
}

/// Execution tier of a tool or console command (ADR 0015).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConsoleTier {
    /// Tier 0: native Rust execution inside `collective` with zero shell.
    Tier0Native,
    /// Tier 1: allowlisted offline build/test/lint command in Zone C.
    Tier1Offline,
    /// Tier 2: escalated command requiring explicit human `ui/confirm`.
    Tier2Escalated,
}

/// Why an outbound egress hostname was rejected.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EgressHostError {
    /// Hostname is empty or exceeds [`MAX_HOSTNAME_LEN`].
    #[error("egress host length is invalid")]
    InvalidLength,
    /// Hostname contains a null byte or ASCII control/whitespace character.
    #[error("egress host contains forbidden control or null character")]
    ForbiddenControlChar,
    /// Hostname contains non-ASCII or disallowed syntax (`@`, `:`, `/`, etc.).
    #[error("egress host contains invalid ASCII hostname characters")]
    InvalidCharacters,
    /// IP literals are never accepted by the domain allowlist proxy.
    #[error("egress host must be a domain name, not an IP literal")]
    IpLiteral,
    /// Localhost and `.local` / `.internal` names are blocked from egress.
    #[error("egress host targets a local/internal name")]
    LocalTarget,
    /// A DNS label is empty, too long, or starts/ends with a hyphen.
    #[error("egress host has an invalid DNS label")]
    InvalidLabel,
}

/// Single-parse strict lowercase ASCII domain name for the Egress Proxy.
///
/// Explicitly rejects null bytes (`\0`), control characters, userinfo (`@`),
/// ports (`:`), paths (`/`), IP literals, and loopback/local names so no
/// downstream parser discrepancy (such as SOCKS5 null-byte truncation) can
/// bypass the allowlist.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EgressHost(String);

impl EgressHost {
    /// Validates and normalizes `raw` as a strict ASCII FQDN (lowercased,
    /// without trailing dot).
    pub fn parse(raw: &str) -> Result<Self, EgressHostError> {
        if raw
            .bytes()
            .any(|b| b == 0 || b.is_ascii_control() || b.is_ascii_whitespace())
        {
            return Err(EgressHostError::ForbiddenControlChar);
        }
        let host = raw.strip_suffix('.').unwrap_or(raw);
        if host.is_empty() || host.len() > MAX_HOSTNAME_LEN {
            return Err(EgressHostError::InvalidLength);
        }
        if !host.is_ascii()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        {
            return Err(EgressHostError::InvalidCharacters);
        }
        let normalized = host.to_ascii_lowercase();
        if normalized.parse::<IpAddr>().is_ok() {
            return Err(EgressHostError::IpLiteral);
        }
        let mut label_count = 0usize;
        let mut last_label = "";
        for label in normalized.split('.') {
            label_count += 1;
            if label.is_empty()
                || label.len() > MAX_LABEL_LEN
                || label.starts_with('-')
                || label.ends_with('-')
            {
                return Err(EgressHostError::InvalidLabel);
            }
            last_label = label;
        }
        // Reject all-numeric and hex-numeric TLDs (`0177.0.0.1`, `0x7f.0.0.1`,
        // `127.1`) that Rust's `IpAddr` rejects but system resolvers interpret
        // as alternate IPv4 literals.
        if is_numeric_label(last_label) {
            return Err(EgressHostError::IpLiteral);
        }
        // Require at least two labels (a bare single-label host is local/intranet)
        // and block reserved local/internal TLDs.
        if label_count < 2 || matches!(last_label, "localhost" | "local" | "internal") {
            return Err(EgressHostError::LocalTarget);
        }
        Ok(Self(normalized))
    }

    /// The normalized lowercase ASCII hostname.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn is_numeric_label(label: &str) -> bool {
    if label.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    label
        .strip_prefix("0x")
        .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

impl fmt::Display for EgressHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_llm_api_domains_are_normalized() {
        let host = EgressHost::parse("API.Anthropic.com.").unwrap();
        assert_eq!(host.as_str(), "api.anthropic.com");
        assert_eq!(
            EgressHost::parse("generativelanguage.googleapis.com")
                .unwrap()
                .as_str(),
            "generativelanguage.googleapis.com"
        );
    }

    #[test]
    fn null_byte_and_parser_confusion_payloads_are_rejected() {
        assert_eq!(
            EgressHost::parse("api.anthropic.com\0.evil.example"),
            Err(EgressHostError::ForbiddenControlChar)
        );
        assert_eq!(
            EgressHost::parse("api.anthropic.com\r\nHost: evil.example"),
            Err(EgressHostError::ForbiddenControlChar)
        );
        assert_eq!(
            EgressHost::parse("api.anthropic.com@evil.example"),
            Err(EgressHostError::InvalidCharacters)
        );
        assert_eq!(
            EgressHost::parse("api.anthropic.com:443"),
            Err(EgressHostError::InvalidCharacters)
        );
        assert_eq!(
            EgressHost::parse("127.0.0.1"),
            Err(EgressHostError::IpLiteral)
        );
        assert_eq!(
            EgressHost::parse("localhost"),
            Err(EgressHostError::LocalTarget)
        );
        assert_eq!(
            EgressHost::parse("metadata.internal"),
            Err(EgressHostError::LocalTarget)
        );
        assert_eq!(
            EgressHost::parse("intranet"),
            Err(EgressHostError::LocalTarget)
        );
        assert_eq!(
            EgressHost::parse("-bad.example.com"),
            Err(EgressHostError::InvalidLabel)
        );
    }
}
