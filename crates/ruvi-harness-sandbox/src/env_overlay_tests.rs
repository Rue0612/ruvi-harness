//! Tests of what an agent sees of a `.env` file, and of what stops it.

use crate::canary::{CANARY_PREFIX, CanaryRegistry, ScanVerdict, SecretScanner, build_canary_env};

fn overlay(original: &str) -> (String, CanaryRegistry) {
    let mut registry = CanaryRegistry::new();
    let text = build_canary_env(original, &mut registry).unwrap();
    (text, registry)
}

fn scan(registry: &CanaryRegistry, text: &str) -> ScanVerdict {
    SecretScanner::new(registry).scan_str(text)
}

#[test]
fn every_value_is_replaced() {
    let (text, _) = overlay(
        "NODE_ENV=development\nexport COLOR = 'teal' # note\nPORT=3000\nEMPTY=\n\nMOTD=\"hello\nworld\"\n",
    );
    assert_eq!(
        text,
        "NODE_ENV=hidden-by-ruvi-harness\nexport COLOR=hidden-by-ruvi-harness\n\
         PORT=hidden-by-ruvi-harness\nEMPTY=\n\nMOTD=hidden-by-ruvi-harness\n"
    );
}

/// Opening the file must not stop the agent over ordinary settings, nor must
/// their values, which ordinary code holds too.
#[test]
fn ordinary_values_stop_nothing() {
    let (text, registry) = overlay("NODE_ENV=development\nSITE=http://localhost:3000\n# a note\n");
    assert_eq!(scan(&registry, &text), ScanVerdict::Clean);
    for value in ["development", "http://localhost:3000"] {
        assert_eq!(scan(&registry, value), ScanVerdict::Clean, "{value}");
    }
}

#[test]
fn a_credential_under_any_name_stops_the_agent_but_its_stand_in_does_not() {
    for value in [
        "postgres://app:sunshine@localhost/app",
        "'postgres://app:sun#shine@localhost/app'",
        "9f86d081884c7d659a2feaa0c55ad015",
    ] {
        let (text, registry) = overlay(&format!("DATABASE_URL={value}\n"));
        assert_eq!(text, "DATABASE_URL=hidden-by-ruvi-harness\n");
        assert_eq!(scan(&registry, &text), ScanVerdict::Clean);
        assert_eq!(
            scan(&registry, value.trim_matches('\'')),
            ScanVerdict::RegisteredSecret,
            "{value}"
        );
    }
}

/// A `#` may cut the value before the part that gives it away.
#[test]
fn an_unquoted_hash_does_not_hide_a_credential() {
    let (_, registry) = overlay("DATABASE_URL=postgres://app:sun#shine@localhost/app\n");
    assert_eq!(
        scan(&registry, "postgres://app:sun#shine@localhost/app"),
        ScanVerdict::RegisteredSecret
    );
}

#[test]
fn a_sensitive_key_keeps_its_canary() {
    let (text, registry) = overlay("API_KEY=abcdefgh\n");
    assert!(text.starts_with(&format!("API_KEY={CANARY_PREFIX}")));
    assert_eq!(scan(&registry, "abcdefgh"), ScanVerdict::RegisteredSecret);
}

/// The text of a comment is hidden, and what it holds counts like the rest.
#[test]
fn comments_are_replaced_and_checked() {
    for original in [
        "  # API_KEY=abcdefgh\n",
        "## export API_KEY=\"abcdefgh\" # old\n",
        "PORT=80 # API_KEY=abcdefgh\n",
        "PORT=\"80\" # API_KEY=abcdefgh\n",
        "PORT= # API_KEY=abcdefgh\n",
        "OTHER_KEY=12345678 # API_KEY=abcdefgh\n",
    ] {
        let (text, registry) = overlay(original);
        assert!(!text.contains("abcdefgh"), "{text}");
        assert_eq!(
            scan(&registry, "abcdefgh"),
            ScanVerdict::RegisteredSecret,
            "{original}"
        );
    }
    let (text, registry) = overlay("# was postgres://app:sunshine@localhost/app before\n");
    assert_eq!(text, "# hidden-by-ruvi-harness\n");
    assert_eq!(
        scan(&registry, "postgres://app:sunshine@localhost/app"),
        ScanVerdict::RegisteredSecret
    );
    assert_eq!(scan(&registry, "before"), ScanVerdict::Clean);
}

/// A comment is free text: nothing in it refuses the file.
#[test]
fn comments_never_refuse_the_file() {
    for comment in ["it's a note", "API_KEY=abc", "API_KEY=\"abc", "KEY = '"] {
        let (text, _) = overlay(&format!("# {comment}\nPORT=80 # {comment}\n"));
        assert_eq!(
            text,
            "# hidden-by-ruvi-harness\nPORT=hidden-by-ruvi-harness\n"
        );
    }
}
