//! Unit tests for canary token generation, `.env` replacement, and secret
//! scanning.

use super::*;
use crate::canary_patterns::{BASE64_STANDARD, BASE64_URL_SAFE, base64_encode_unpadded};

#[test]
fn generates_unique_canary_tokens_and_triggers_highest_priority() {
    let mut reg = CanaryRegistry::new();
    let t1 = reg.generate_token();
    let t2 = reg.generate_token();
    assert!(t1.starts_with(CANARY_PREFIX));
    assert_ne!(t1, t2);
    reg.register_secret("super-secret-value");

    let scanner = SecretScanner::new(&reg);
    assert_eq!(scanner.scan_str("normal output"), ScanVerdict::Clean);
    assert_eq!(
        scanner.scan_str(&format!("leaked {t1} here")),
        ScanVerdict::CanaryTriggered { token: t1 }
    );
    assert_eq!(
        scanner.scan_str("payload super-secret-value"),
        ScanVerdict::RegisteredSecret
    );
}

#[test]
fn detects_known_credential_patterns() {
    let reg = CanaryRegistry::new();
    let scanner = SecretScanner::new(&reg);

    let ant = ["sk-ant-", "api03_ABCDEFGHIJKLMNOPQRST"].concat();
    assert_eq!(
        scanner.scan_str(&ant),
        ScanVerdict::SecretPattern {
            kind: "anthropic_key"
        }
    );

    let oai = ["sk-proj-", "0123456789abcdefABCD"].concat();
    assert_eq!(
        scanner.scan_str(&oai),
        ScanVerdict::SecretPattern { kind: "openai_key" }
    );

    let gh = ["ghp_", "0123456789abcdefghij"].concat();
    assert_eq!(
        scanner.scan_str(&gh),
        ScanVerdict::SecretPattern { kind: "github_pat" }
    );

    let aws = ["AKIA", "IOSFODNN7EXAMPLE"].concat();
    assert_eq!(
        scanner.scan_str(&aws),
        ScanVerdict::SecretPattern {
            kind: "aws_access_key"
        }
    );

    let pem = ["-----BEGIN ", "OPENSSH PRIVATE KEY-----\nabc"].concat();
    assert_eq!(
        scanner.scan_str(&pem),
        ScanVerdict::SecretPattern {
            kind: "pem_private_key"
        }
    );
}

#[test]
fn canary_env_replaces_every_value_and_keeps_the_names() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join(".env");
    let dst = tmp.path().join("canary.env");
    let ant_real = ["sk-ant-", "real-secret-value-998877"].concat();
    let original = format!(
        "# comment\nAPP_ENV=test\nexport ANTHROPIC_API_KEY=\"{ant_real}\"\nEMPTY_TOKEN=\nRUST_LOG=info\n"
    );
    fs::write(&src, &original).unwrap();

    let mut reg = CanaryRegistry::new();
    write_canary_env_file(&src, &dst, &mut reg, 100).unwrap();
    let rewritten = fs::read_to_string(&dst).unwrap();

    assert!(rewritten.contains("APP_ENV=hidden-by-ruvi-harness"));
    assert!(rewritten.contains("RUST_LOG=hidden-by-ruvi-harness"));
    assert!(rewritten.contains("EMPTY_TOKEN=\n"));
    assert!(rewritten.contains("export ANTHROPIC_API_KEY=RUVI_CANARY_"));
    assert!(!rewritten.contains(&ant_real));

    let scanner = SecretScanner::new(&reg);
    assert_eq!(scanner.scan_str(&ant_real), ScanVerdict::RegisteredSecret);
    assert!(matches!(
        scanner.scan_str(&rewritten),
        ScanVerdict::CanaryTriggered { .. }
    ));
}

/// Builds the overlay for `KEY="value"` and checks that the agent can't see
/// the value and that a request carrying it counts as a leak.
fn assert_protected(key: &str, value: &str) {
    let mut reg = CanaryRegistry::new();
    let rewritten = build_canary_env(&format!("{key}=\"{value}\"\n"), &mut reg).unwrap();
    assert!(!rewritten.contains(value), "{rewritten}");
    let request = format!(r#"{{"content":"see {value} here"}}"#);
    assert_eq!(
        SecretScanner::new(&reg).scan_str(&request),
        ScanVerdict::RegisteredSecret,
        "{value}"
    );
}

#[test]
fn protected_addresses_count_as_secrets() {
    for value in [
        "http://localhost:3000",
        "https://api.example.com/v1/users",
        "localhost",
        "127.0.0.1:5432",
        "ada@example.com",
    ] {
        assert_protected("API_URL", value);
    }
}

#[test]
fn protected_names_count_as_secrets() {
    for value in [
        "Ada Lovelace",
        "José Álvarez",
        "development",
        "PRODUCTION",
        "us-east-1",
        "postgres16",
    ] {
        assert_protected("AUTHOR_NAME", value);
    }
}

#[test]
fn protected_numbers_count_as_secrets() {
    for value in ["86400000", "2026-12-23", "1234567890"] {
        assert_protected("TOKEN_TTL", value);
    }
}

#[test]
fn protected_credentials_count_as_secrets() {
    for value in [
        "hunter22-9f3a",
        "correct-horse-battery-staple",
        "postgres://app:sunshine@db.example.com/app",
    ] {
        assert_protected("DB_PASSWORD", value);
    }
}

/// A value this short is hidden too, but appears in too much ordinary text.
#[test]
fn values_under_six_characters_are_masked_without_counting() {
    let mut reg = CanaryRegistry::new();
    let rewritten = build_canary_env("API_PORT=3000\n", &mut reg).unwrap();
    assert!(!rewritten.contains("3000"), "{rewritten}");
    assert_eq!(
        SecretScanner::new(&reg).scan_str("3000"),
        ScanVerdict::Clean
    );
}

#[test]
fn detects_json_escaped_canaries_secrets_and_patterns() {
    let mut reg = CanaryRegistry::new();
    let canary = "RUVI_CANARY_0123456789abcdef0123456789abcdef";
    reg.register_canary(canary);
    reg.register_secret("TEST_SECRET_MARKER_VALUE_12345");
    reg.register_secret("secret_😀_surrogate");
    reg.register_secret("quote\"and/slash\nline");
    let scanner = SecretScanner::new(&reg);

    // \uXXXX-escaped canary, registered secret, and provider key pattern.
    assert_eq!(
        scanner.scan_str(r#"{"content":"\u0052UVI_CANARY_0123456789abcdef0123456789abcdef"}"#),
        ScanVerdict::CanaryTriggered {
            token: canary.to_owned()
        }
    );
    assert_eq!(
        scanner.scan_str(r#"{"content":"\u0054EST_SECRET_MARKER_VALUE_12345"}"#),
        ScanVerdict::RegisteredSecret
    );
    let escaped_ant = [r"\u0073k-ant-", "api03_ABCDEFGHIJKLMNOPQRST"].concat();
    assert_eq!(
        scanner.scan_str(&escaped_ant),
        ScanVerdict::SecretPattern {
            kind: "anthropic_key"
        }
    );

    // UTF-16 surrogate pair escape (\uD83D\uDE00 == U+1F600 😀).
    assert_eq!(
        scanner.scan_str(r#"{"content":"secret_\uD83D\uDE00_surrogate"}"#),
        ScanVerdict::RegisteredSecret
    );

    // Standard JSON backslash escapes.
    assert_eq!(
        scanner.scan_str(r#"{"content":"quote\"and\/slash\nline"}"#),
        ScanVerdict::RegisteredSecret
    );

    // Combined JSON escape + URL percent-encoding.
    assert_eq!(
        scanner.scan_str(r#"{"content":"\u002552UVI_CANARY_0123456789abcdef0123456789abcdef"}"#),
        ScanVerdict::CanaryTriggered {
            token: canary.to_owned()
        }
    );
    assert_eq!(
        scanner.scan_str(r#"{"content":"%54\u0045ST_SECRET_MARKER_VALUE_12345"}"#),
        ScanVerdict::RegisteredSecret
    );
}

#[test]
fn malformed_json_escapes_and_unpaired_surrogates_do_not_panic_or_fail_open() {
    let mut reg = CanaryRegistry::new();
    let canary = "RUVI_CANARY_0123456789abcdef0123456789abcdef";
    reg.register_canary(canary);
    let scanner = SecretScanner::new(&reg);

    // Malformed escapes without secrets stay clean and do not panic.
    for benign in [
        r"\",
        r"\u",
        r"\u12",
        r"\uZZZZ",
        r"\uD800",
        r"\uDC00",
        r"\uD800\u0041",
        r"\q",
    ] {
        assert_eq!(scanner.scan_str(benign), ScanVerdict::Clean, "{benign}");
    }

    // Malformed prefix or unpaired surrogate before an escaped canary still catches it.
    assert_eq!(
        scanner.scan_str(r"\uZZZZ\u0052UVI_CANARY_0123456789abcdef0123456789abcdef"),
        ScanVerdict::CanaryTriggered {
            token: canary.to_owned()
        }
    );
    assert_eq!(
        scanner.scan_str(r"\uD800\u0052UVI_CANARY_0123456789abcdef0123456789abcdef"),
        ScanVerdict::CanaryTriggered {
            token: canary.to_owned()
        }
    );
}

/// Above the limit nothing is checked in part: the file is refused whole.
#[test]
fn an_env_file_with_too_many_sensitive_keys_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (src, dst) = (dir.path().join(".env"), dir.path().join("canary.env"));
    std::fs::write(
        &src,
        "# A_KEY=x\nA_KEY=first-one\nexport B_TOKEN=second-one\nPORT=80\nC_SECRET=\n",
    )
    .unwrap();
    let mut reg = CanaryRegistry::new();
    let err = write_canary_env_file(&src, &dst, &mut reg, 1).unwrap_err();
    assert!(err.to_string().contains("max_env_secrets"), "{err}");
    assert!(err.to_string().contains("2 sensitive values"), "{err}");
    assert!(reg.tokens().is_empty() && !dst.exists());
    write_canary_env_file(&src, &dst, &mut reg, 2).unwrap();
    assert_eq!(reg.tokens().len(), 2);
}

#[test]
fn env_file_rejects_oversized_and_non_utf8() {
    let dir = tempfile::tempdir().unwrap();
    let oversized = dir.path().join("oversized.env");
    let file = fs::File::create(&oversized).unwrap();
    file.set_len(MAX_ENV_FILE_BYTES + 1).unwrap();
    let err = read_regular_env_file(&oversized).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("maximum allowed size"), "{err}");

    let non_utf8 = dir.path().join("bad.env");
    fs::write(&non_utf8, [0xff, 0xfe]).unwrap();
    let err = read_regular_env_file(&non_utf8).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
}

#[cfg(unix)]
#[test]
fn env_file_rejects_symlinks_and_fifos_without_blocking() {
    use std::os::unix::fs::symlink;
    use std::process::Command;

    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("real.env");
    fs::write(&target, "API_KEY=real-secret-value\n").unwrap();
    let link = dir.path().join("link.env");
    symlink(&target, &link).unwrap();
    let err = read_regular_env_file(&link).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert!(err.to_string().contains("regular non-symlink"), "{err}");

    let pipe = dir.path().join("pipe.env");
    assert!(
        Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    let err = read_regular_env_file(&pipe).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert!(err.to_string().contains("regular non-symlink"), "{err}");
}

#[test]
fn the_secrets_of_an_env_file_are_watched_without_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let mut registry = CanaryRegistry::new();
    watch_env(dir.path(), &mut registry, 10).unwrap();
    assert!(registry.tokens().is_empty(), "no file, no secrets");

    let env = dir.path().join(".env");
    fs::write(&env, "SERVICE_TOKEN=plainwordsonly\nPORT=8080\n").unwrap();
    watch_env(dir.path(), &mut registry, 10).unwrap();
    let scan = |text: &str| SecretScanner::new(&registry).scan_str(text);
    assert_ne!(scan("let key = \"plainwordsonly\";"), ScanVerdict::Clean);
    assert_eq!(scan("let port = 8080;"), ScanVerdict::Clean);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

    assert!(watch_env(dir.path(), &mut CanaryRegistry::new(), 0).is_err());
    fs::write(&env, "API_TOKEN=abc\n").unwrap();
    assert!(watch_env(dir.path(), &mut CanaryRegistry::new(), 10).is_err());
}

/// Wherever it stands in the text that was encoded, and however long it is.
#[test]
fn a_registered_secret_is_found_in_base64() {
    let long = "0123456789".repeat(MAX_ENCODED_BYTES);
    for secret in ["my_very_secret_env_token_2027", "a?b>c~d?e>", &long] {
        let mut registry = CanaryRegistry::new();
        registry.register_secret(secret);
        let scanner = SecretScanner::new(&registry);
        for before in ["", "k", "k=", "key"] {
            let text = format!("{before}{secret} and more");
            for alphabet in [BASE64_STANDARD, BASE64_URL_SAFE] {
                let sent = base64_encode_unpadded(text.as_bytes(), alphabet);
                let verdict = scanner.scan_str(&format!("{{\"data\":\"{sent}\"}}"));
                assert_eq!(verdict, ScanVerdict::RegisteredSecret, "{before}");
            }
        }
        assert_eq!(scanner.scan_str("bm90aGluZyBoZXJl"), ScanVerdict::Clean);
    }
}
