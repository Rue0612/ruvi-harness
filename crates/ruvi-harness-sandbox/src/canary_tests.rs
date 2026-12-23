//! Unit tests for canary token generation, `.env` replacement, and secret
//! scanning.

use super::*;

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
fn canary_env_replaces_sensitive_keys_and_preserves_non_sensitive_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join(".env");
    let dst = tmp.path().join("canary.env");
    let ant_real = ["sk-ant-", "real-secret-value-998877"].concat();
    let original = format!(
        "# comment\nAPP_ENV=test\nexport ANTHROPIC_API_KEY=\"{ant_real}\"\nEMPTY_TOKEN=\nRUST_LOG=info\n"
    );
    fs::write(&src, &original).unwrap();

    let mut reg = CanaryRegistry::new();
    write_canary_env_file(&src, &dst, &mut reg).unwrap();
    let rewritten = fs::read_to_string(&dst).unwrap();

    assert!(rewritten.contains("# comment"));
    assert!(rewritten.contains("APP_ENV=test"));
    assert!(rewritten.contains("RUST_LOG=info"));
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

/// An address, a name or a number under a sensitive key is hidden from the
/// agent, but seeing it in a request does not mean a secret leaked.
#[test]
fn everyday_values_are_masked_without_counting_as_secrets() {
    let mut reg = CanaryRegistry::new();
    let rewritten = build_canary_env(
        "API_URL=http://localhost:3000\nAUTHOR_NAME=\"Ada Lovelace\"\nTOKEN_TTL=86400\nDB_PASSWORD=hunter22-9f3a\n",
        &mut reg,
    );
    let scanner = SecretScanner::new(&reg);
    for value in ["http://localhost:3000", "Ada Lovelace", "86400"] {
        assert!(!rewritten.contains(value), "{rewritten}");
        assert_eq!(scanner.scan_str(value), ScanVerdict::Clean, "{value}");
    }
    assert_eq!(
        scanner.scan_str("hunter22-9f3a"),
        ScanVerdict::RegisteredSecret
    );
}
