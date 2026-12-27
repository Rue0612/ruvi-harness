//! Tests for reading `.env` files the way common loaders do.

use std::fs;
use std::io;

use crate::canary::{
    CANARY_PREFIX, CanaryRegistry, ScanVerdict, SecretScanner, build_canary_env,
    write_canary_env_file,
};

/// Room for every value of the small files below.
const LIMIT: usize = 100;

/// Writes the overlay of `original` and returns it with its registry.
fn overlay(original: &str, limit: usize) -> io::Result<(String, CanaryRegistry)> {
    let dir = tempfile::tempdir()?;
    let (src, dst) = (dir.path().join(".env"), dir.path().join("canary.env"));
    fs::write(&src, original)?;
    let mut registry = CanaryRegistry::new();
    let written = write_canary_env_file(&src, &dst, &mut registry, limit);
    if written.is_err() {
        assert!(registry.tokens().is_empty() && !dst.exists());
    }
    written?;
    Ok((fs::read_to_string(&dst)?, registry))
}

/// Checks that each of `parts` is replaced in the overlay and recognized, and
/// that the file's last line, `PORT=80`, is still a line of its own.
fn assert_read(assignment: &str, parts: &[&str]) {
    let (text, registry) = overlay(&format!("{assignment}\nPORT=80\n"), LIMIT).unwrap();
    assert!(
        text.ends_with("\nPORT=hidden-by-ruvi-harness\n"),
        "{assignment}: {text}"
    );
    assert_eq!(text.lines().count(), 2, "{assignment}: {text}");
    assert_eq!(text.matches(CANARY_PREFIX).count(), 1, "{assignment}");
    for part in parts {
        assert!(!text.contains(part), "{assignment}: {text}");
        assert_eq!(
            SecretScanner::new(&registry).scan_str(part),
            ScanVerdict::RegisteredSecret,
            "{assignment}: {part}"
        );
    }
}

/// Checks that the file is refused with a message naming `line` and `why`.
fn assert_refused(original: &str, line: usize, why: &str) {
    let err = overlay(original, LIMIT).map(|(text, _)| text).unwrap_err();
    let message = err.to_string();
    assert!(message.contains("agent was not started"), "{message}");
    assert!(message.contains(&format!("line {line} ")), "{message}");
    assert!(message.contains(why), "{message}");
}

#[test]
fn quoted_values_may_span_lines() {
    for quote in ['"', '\'', '`'] {
        assert_read(
            &format!("API_KEY={quote}first-line-1\n\nsecond-line-2\n  third-line-3{quote}"),
            &["first-line-1", "second-line-2", "third-line-3"],
        );
    }
}

#[test]
fn a_comment_after_a_value_is_not_part_of_it() {
    for value in [
        "\"abcdefgh12345\" # note",
        "'abcdefgh12345'\t# it's a \"note\"",
        "\"abcdefgh12345\"#note",
        "abcdefgh12345 # note",
        "\"abcdefgh\n12345678\" # note",
    ] {
        let first = if value.contains('\n') {
            "abcdefgh"
        } else {
            "abcdefgh12345"
        };
        assert_read(&format!("API_KEY={value}"), &[first]);
    }
}

#[test]
fn a_hash_inside_quotes_belongs_to_the_value() {
    assert_read("API_KEY=\"ab #cdefgh\"", &["ab #cdefgh"]);
    assert_read("API_KEY='#abcdefgh'", &["#abcdefgh"]);
}

/// Loaders disagree about a `#` in an unquoted value: every reading counts.
#[test]
fn an_unquoted_hash_is_read_both_ways() {
    assert_read("API_KEY=abcdefgh#12345", &["abcdefgh", "abcdefgh#12345"]);
    assert_read("SERVICE_AUTH=ab#cdefgh", &["ab#cdefgh"]);
    assert_read("SERVICE_AUTH=ab #cdefgh", &["ab #cdefgh"]);
    assert_read("API_KEY=#abcdefgh", &["#abcdefgh"]);
}

/// Shells join quoted and unquoted parts, and other loaders keep the quotes.
#[test]
fn quotes_inside_an_unquoted_value_are_read_both_ways() {
    assert_read(
        "API_KEY=abcd'efgh'\"12345\"",
        &["abcd'efgh'\"12345\"", "abcdefgh12345"],
    );
}

#[test]
fn escapes_count_as_written_and_as_decoded() {
    assert_read(
        r#"API_KEY="abc\"def\\ghi""#,
        &[r#"abc\"def\\ghi"#, r#"abc"def\ghi"#],
    );
    assert_read(
        r"API_KEY=first-line-1\nsecond-line-2",
        &[
            r"first-line-1\nsecond-line-2",
            "first-line-1",
            "second-line-2",
        ],
    );
}

#[test]
fn exports_spaces_and_line_endings_are_understood() {
    assert_read("export API_KEY=\"abcdefgh\"", &["abcdefgh"]);
    assert_read("  export\tAPI_KEY = 'abcdefgh'  ", &["abcdefgh"]);
    assert_read("\u{feff}API_KEY=abcdefgh", &["abcdefgh"]);
    assert_read(
        "API_KEY=\"first-line-1\r\nsecond-line-2\"\r",
        &["first-line-1", "second-line-2"],
    );
    let (text, _) = overlay("# note\rAPI_KEY=abcdefgh\rPORT=80", LIMIT).unwrap();
    assert!(!text.contains("abcdefgh"), "{text}");
}

/// Values and comments go, and the lines stay in their order.
#[test]
fn the_layout_is_kept() {
    let original = "# it's a note\n\nMOTD=\"hello\nworld\" # hi\r\nNAME=it's\nPORT=80";
    let (text, registry) = overlay(original, LIMIT).unwrap();
    let hidden = "hidden-by-ruvi-harness";
    assert_eq!(
        text,
        format!("# {hidden}\n\nMOTD={hidden}\nNAME={hidden}\nPORT={hidden}\n")
    );
    assert!(registry.tokens().is_empty());
}

#[test]
fn an_empty_value_keeps_its_key_only() {
    let (text, registry) = overlay("API_KEY=\"\" # old one\nB_KEY=\n", LIMIT).unwrap();
    assert_eq!(text, "API_KEY=\nB_KEY=\n");
    assert!(registry.tokens().is_empty());
}

/// The frame of a PEM block is public text, unlike the lines inside it.
#[test]
fn pem_frames_do_not_count() {
    let assignment =
        "TLS_KEY=\"-----BEGIN CERTIFICATE-----\nabcdefgh12345\n-----END CERTIFICATE-----\"";
    assert_read(assignment, &["abcdefgh12345"]);
    let (_, registry) = overlay(assignment, LIMIT).unwrap();
    assert_eq!(
        SecretScanner::new(&registry).scan_str("-----BEGIN CERTIFICATE-----"),
        ScanVerdict::Clean
    );
}

#[test]
fn files_that_cannot_be_read_with_certainty_are_refused() {
    for (original, line, why) in [
        ("PORT=80\nAPI_KEY=\"abc\ndef\n", 2, "never closed"),
        ("API_KEY='abc", 1, "never closed"),
        ("API_KEY=\"abc\"def\n", 1, "after the closing quote"),
        ("API_KEY='abc\\'def'\n", 1, "backslash"),
        ("API_KEY=abc\\\ndef=\n", 1, "backslash"),
        ("PORT=80\nAPI_KEY=abc\ndefgh\n", 3, "KEY=value"),
        ("API_KEY: abcdefgh\n", 1, "KEY=value"),
        ("API_KEY: abcdefgh=\n", 1, "KEY=value"),
        ("=abc\n", 1, "KEY=value"),
        ("MOTD=\"hi\nAPI_KEY=abcdefgh\nEND=\"\n", 2, "closing quote"),
    ] {
        assert_refused(original, line, why);
    }
}

#[test]
fn base64_padding_inside_a_value_is_not_another_key() {
    assert_read("DEPLOY_KEY=\"abcdefgh\nabcdAPIefgh==\"", &["abcdAPIefgh=="]);
}

/// The check's memory grows with each line it looks for, not with each key.
#[test]
fn each_line_of_a_value_counts_towards_the_limit() {
    let original = "API_KEY=\"first-line-1\nsecond-line-2\nthird-line-3\"\n";
    let err = overlay(original, 2).map(|(text, _)| text).unwrap_err();
    assert!(err.to_string().contains("max_env_secrets"), "{err}");
    overlay(original, 3).unwrap();
}

/// So does a credential under another name or in a comment; ordinary values
/// don't.
#[test]
fn everything_looked_for_counts_towards_the_limit() {
    let original = "PORT=80\nSITE=http://localhost\nDB=pg://a:sunshine@db\n# B_KEY=abcdefgh\n";
    let err = overlay(original, 1).map(|(text, _)| text).unwrap_err();
    assert!(err.to_string().contains("2 sensitive values"), "{err}");
    overlay(original, 2).unwrap();
}

#[test]
fn a_short_password_key_or_token_refuses_the_file() {
    for assignment in [
        "DB_PASSWORD=abc12",
        "PGPASSWORD=12345",
        "MYSQL_PWD='abc'",
        "SMTP_PASS=abc",
        "API_KEY=\"abc12\"",
        "apiKey=abc12",
        "sshKey=abc12",
        "export GITHUB_TOKEN=abc12",
        "JWT_SECRET_DEV=abc12",
        "TOKEN_2=abc12",
        "AWS_CREDENTIALS=abc",
        "API_KEY=abc # for local runs",
        "API_KEY=ab#cdefgh",
        "API_KEY=#ab12",
        r#"API_KEY="ab\"cd""#,
        "API_KEY=ab''''cd",
    ] {
        let original = format!("PORT=80\n# note\n{assignment}\n");
        assert_refused(&original, 3, "too short");
        let err = overlay(&original, LIMIT).map(|(text, _)| text).unwrap_err();
        let value = assignment.split_once('=').unwrap().1;
        assert!(!err.to_string().contains(value), "{err}");
        let mut registry = CanaryRegistry::new();
        assert!(
            build_canary_env(&original, &mut registry).is_err(),
            "{assignment}"
        );
        assert!(registry.tokens().is_empty());
    }
}

/// A name that can refuse a short value protects a longer one.
#[test]
fn a_longer_pwd_is_protected() {
    assert_read("MYSQL_PWD=abcdefgh", &["abcdefgh"]);
}

#[test]
fn a_refusal_names_the_key_and_the_first_line_of_the_value() {
    assert_refused("A=\"x\ny\"\r\nDB_PASSWORD='ab'\r\n", 3, "sets DB_PASSWORD ");
}

#[test]
fn short_ordinary_values_do_not_refuse_the_file() {
    for assignment in [
        "API_PORT=3000",
        "API_PROVIDER=aws",
        "AUTH_MODE=jwt",
        "MAX_TOKENS=4000",
        "TOKEN_TTL=3600",
        "tokenTtl=3600",
        "TOKEN_EXPIRES_IN=1h",
        "PASSWORD_MIN_LENGTH=8",
        "SSH_KEY_TYPE=rsa",
        "KEY_ID=7",
        "USE_TOKEN=true",
        "PASS_THROUGH=off",
        "BYPASS=abc",
        "COISA=abc12",
        "DB_PASSWORD=",
        "DB_PASSWORD=\"\"",
        "DB_PASSWORD= # set me",
        "DB_PASSWORD=abc123",
    ] {
        assert!(
            overlay(&format!("{assignment}\n"), LIMIT).is_ok(),
            "{assignment}"
        );
    }
}
