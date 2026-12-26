//! Differential tests verifying exact [`ScanVerdict`] parity between the
//! single-pass Aho-Corasick [`SecretScanner`] and a reference implementation
//! of the original multi-pass scanner, plus cache invalidation and lazy-decode
//! allocation tests.

use std::sync::atomic::Ordering;

use super::*;
use crate::canary_patterns::detect_secret_pattern;

/// Reference implementation matching the original pre-Aho-Corasick scanner.
fn reference_scan_str(registry: &CanaryRegistry, payload: &str) -> ScanVerdict {
    let percent_decoded = percent_decode_if_present(payload);
    let json_unescaped = json_unescape_if_present(payload);
    let json_percent_decoded = json_unescaped
        .as_deref()
        .and_then(percent_decode_if_present);
    let candidates = [
        Some(payload),
        percent_decoded.as_deref(),
        json_unescaped.as_deref(),
        json_percent_decoded.as_deref(),
    ];
    for token in &registry.canaries {
        if candidates
            .iter()
            .flatten()
            .any(|text| text.contains(token.as_str()))
        {
            return ScanVerdict::CanaryTriggered {
                token: token.clone(),
            };
        }
        if let Some(variants) = registry.encoded_canaries.get(token)
            && variants.iter().any(|encoded| {
                candidates
                    .iter()
                    .flatten()
                    .any(|text| text.contains(encoded.as_str()))
            })
        {
            return ScanVerdict::CanaryTriggered {
                token: token.clone(),
            };
        }
    }
    for secret in &registry.secrets {
        if candidates
            .iter()
            .flatten()
            .any(|text| text.contains(secret.as_str()))
        {
            return ScanVerdict::RegisteredSecret;
        }
    }
    if let Some(kind) = candidates
        .iter()
        .flatten()
        .find_map(|text| detect_secret_pattern(text))
    {
        return ScanVerdict::SecretPattern { kind };
    }
    ScanVerdict::Clean
}

fn build_test_registry() -> (CanaryRegistry, String, String) {
    let mut reg = CanaryRegistry::new();
    let c1 = "RUVI_CANARY_11111111111111111111111111111111".to_owned();
    let c2 = "RUVI_CANARY_99999999999999999999999999999999".to_owned();
    reg.register_canary(c2.clone());
    reg.register_canary(c1.clone());
    reg.register_secret("TOP_SECRET_VALUE_ALPHA_999");
    reg.register_secret("secret_😀_surrogate");
    reg.register_secret("quote\"and/slash\nline");
    reg.register_secret("struct\":\"secret");
    (reg, c1, c2)
}

fn all_pattern_samples() -> Vec<(String, &'static str)> {
    vec![
        (
            ["sk-ant-", "api03_ABCDEFGHIJKLMNOPQRST"].concat(),
            "anthropic_key",
        ),
        (["sk-proj-", "0123456789abcdefABCD"].concat(), "openai_key"),
        (["ghp_", "0123456789abcdefghij"].concat(), "github_pat"),
        (
            ["github_pat_", "0123456789abcdef_GHIJ"].concat(),
            "github_pat",
        ),
        (["gho_", "0123456789abcdefghij"].concat(), "github_token"),
        (["ghs_", "0123456789abcdefghij"].concat(), "github_token"),
        (["ghu_", "0123456789abcdefghij"].concat(), "github_token"),
        (["ghr_", "0123456789abcdefghij"].concat(), "github_token"),
        (["xoxb-", "0123456789-abcdefghij"].concat(), "slack_token"),
        (["xoxp-", "0123456789-abcdefghij"].concat(), "slack_token"),
        (["xoxa-", "0123456789-abcdefghij"].concat(), "slack_token"),
        (
            ["AIza", "SyDaB1234567890_abcdefghijklmnopqrs"].concat(),
            "google_api_key",
        ),
        (["AKIA", "IOSFODNN7EXAMPLE"].concat(), "aws_access_key"),
        (["ASIA", "IOSFODNN7EXAMPLE"].concat(), "aws_sts_key"),
        (
            ["-----BEGIN ", "RSA PRIVATE KEY-----\nMIIE..."].concat(),
            "pem_private_key",
        ),
    ]
}

#[test]
fn differential_parity_across_all_15_credential_patterns_and_near_misses() {
    let (reg, _, _) = build_test_registry();
    let scanner = SecretScanner::new(&reg);

    for (sample, expected_kind) in all_pattern_samples() {
        let got = scanner.scan_str(&sample);
        let expected = reference_scan_str(&reg, &sample);
        assert_eq!(got, expected, "parity mismatch for {expected_kind}");
        assert_eq!(
            got,
            ScanVerdict::SecretPattern {
                kind: expected_kind
            },
            "wrong kind for {sample}"
        );
    }

    // Near misses (too short suffix, too long AWS suffix, PEM cert without PRIVATE KEY-----).
    let near_misses = [
        "sk-ant-short",
        "sk-proj-short",
        "ghp_short123",
        "github_pat_short123",
        "gho_short",
        "xoxb-short",
        "AIzaShortKey",
        "AKIAIOSFODNN7EXAMPLEEXTRA",
        "AKIA12345",
        "ASIAIOSFODNN7EXAMPLEEXTRA",
        "-----BEGIN CERTIFICATE-----\nabc\n-----END CERTIFICATE-----",
        "PRIVATE KEY----- without begin marker",
        "normal JSON with 50% discount and \\q unknown escape",
    ];
    for payload in near_misses {
        let got = scanner.scan_str(payload);
        let expected = reference_scan_str(&reg, payload);
        assert_eq!(got, expected, "near-miss parity mismatch: {payload}");
        assert_eq!(
            got,
            ScanVerdict::Clean,
            "near-miss false positive: {payload}"
        );
    }
}

#[test]
fn differential_parity_across_encodings_and_mixed_priorities() {
    let (reg, c1, c2) = build_test_registry();
    let scanner = SecretScanner::new(&reg);
    let ant = ["sk-ant-", "api03_ABCDEFGHIJKLMNOPQRST"].concat();
    let aws = ["AKIA", "IOSFODNN7EXAMPLE"].concat();
    let pem = ["-----BEGIN ", "OPENSSH PRIVATE KEY-----\nabc"].concat();

    let mut payloads = vec![
        String::new(),
        "clean payload 100% safe".to_owned(),
        format!("prefix {c1} suffix"),
        format!("both canaries {c2} before {c1}"),
        format!("secret TOP_SECRET_VALUE_ALPHA_999 and canary {c1}"),
        format!("pattern {ant} and secret TOP_SECRET_VALUE_ALPHA_999"),
        format!("low pattern {pem} then {aws} then {ant}"),
        "percent %52UVI_CANARY_11111111111111111111111111111111".to_owned(),
        r#"{"content":"\u0052UVI_CANARY_11111111111111111111111111111111"}"#.to_owned(),
        r#"{"content":"\u002552UVI_CANARY_11111111111111111111111111111111"}"#.to_owned(),
        r#"{"content":"secret_\uD83D\uDE00_surrogate"}"#.to_owned(),
        r#"{"content":"quote\"and\/slash\nline"}"#.to_owned(),
        r"\uZZZZ\u0052UVI_CANARY_11111111111111111111111111111111".to_owned(),
        r"\uD800\u0052UVI_CANARY_11111111111111111111111111111111".to_owned(),
        format!(r"raw {aws} and escaped \u0073k-ant-api03_ABCDEFGHIJKLMNOPQRST"),
        format!("raw {ant} and percent %54OP_SECRET_VALUE_ALPHA_999"),
        "raw TOP_SECRET_VALUE_ALPHA_999 and percent %52UVI_CANARY_11111111111111111111111111111111"
            .to_owned(),
    ];

    // Base64 alignment variants (standard and URL-safe, all 3 alignments).
    for variant in base64_canary_variants(&c1) {
        payloads.push(format!("b64-wrap-{variant}-end"));
    }

    for payload in &payloads {
        let got = scanner.scan_str(payload);
        let expected = reference_scan_str(&reg, payload);
        assert_eq!(got, expected, "parity mismatch for payload: {payload}");
    }
}

#[test]
fn cache_invalidates_when_registry_mutates_and_lazy_decode_avoids_spurious_copies() {
    let mut reg = CanaryRegistry::new();
    let scanner_before = SecretScanner::new(&reg);
    assert_eq!(
        scanner_before.scan_str("late-secret-778899"),
        ScanVerdict::Clean
    );

    reg.register_secret("late-secret-778899");
    assert_eq!(
        SecretScanner::new(&reg).scan_str("late-secret-778899"),
        ScanVerdict::RegisteredSecret
    );

    let late_canary = "RUVI_CANARY_abcdefabcdefabcdefabcdefabcdefab";
    reg.register_canary(late_canary);
    let scanner = SecretScanner::new(&reg);
    assert_eq!(
        scanner.scan_str(late_canary),
        ScanVerdict::CanaryTriggered {
            token: late_canary.to_owned()
        }
    );

    // Lazy decode: spurious `%` (non-hex) and `\` (non-JSON-escape) allocate zero copies.
    let before_pct = reg
        .scan_stats()
        .percent_decode_allocs
        .load(Ordering::Relaxed);
    let before_json = reg
        .scan_stats()
        .json_unescape_allocs
        .load(Ordering::Relaxed);
    assert_eq!(
        scanner.scan_str(r"50% done and 100%Z with \q and \uZZZZ and trailing \"),
        ScanVerdict::Clean
    );
    assert_eq!(
        reg.scan_stats()
            .percent_decode_allocs
            .load(Ordering::Relaxed),
        before_pct
    );
    assert_eq!(
        reg.scan_stats()
            .json_unescape_allocs
            .load(Ordering::Relaxed),
        before_json
    );

    // Short-circuit on raw canary hit skips percent and JSON decoding even when valid escapes exist.
    let payload_with_escapes = format!(r"50%20done \n {late_canary}");
    assert_eq!(
        scanner.scan_str(&payload_with_escapes),
        ScanVerdict::CanaryTriggered {
            token: late_canary.to_owned()
        }
    );
    assert_eq!(
        reg.scan_stats()
            .percent_decode_allocs
            .load(Ordering::Relaxed),
        before_pct
    );
    assert_eq!(
        reg.scan_stats()
            .json_unescape_allocs
            .load(Ordering::Relaxed),
        before_json
    );
}
