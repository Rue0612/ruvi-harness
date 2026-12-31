//! Tests of what the secret check looks for in a `.envrc`.

use std::fs;
use std::io;
use std::time::{Duration, Instant};

use super::{MAX_VALUE_BYTES, watch_envrc};
use crate::canary::{CanaryRegistry, ScanVerdict, SecretScanner};

const LIMIT: usize = 100;
/// Far above what a debug build takes on a busy machine.
const DEADLINE: Duration = Duration::from_secs(20);

fn watch(script: &str, limit: usize) -> (io::Result<()>, CanaryRegistry) {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join(".envrc"), script).unwrap();
    let mut registry = CanaryRegistry::new();
    let result = watch_envrc(tmp.path(), &mut registry, limit);
    (result, registry)
}

fn stops(registry: &CanaryRegistry, text: &str) -> bool {
    SecretScanner::new(registry).scan_str(text) == ScanVerdict::RegisteredSecret
}

/// Wherever the script sets it, and however it is quoted.
#[test]
fn a_sensitive_value_stops_the_agent() {
    for script in [
        "export API_KEY=correct-horse\n",
        "  API_KEY='correct-horse' # note\n",
        "export MODE=dev API_KEY=\"correct-horse\"\n",
        "API_KEY=correct-horse; export API_KEY\n",
        "if true; then export API_KEY=correct-horse; fi\n",
        "API_KEY=correct-horse make deploy\n",
        "login --api-key=correct-horse\n",
        "# export API_KEY=correct-horse\n",
        "echo done # API_KEY=correct-horse\n",
        "# don't forget\nexport API_KEY=correct-horse\n",
        "export API_KEY=correct\\-horse\n",
        "export API_KEY='correct'-\"horse\"\n",
        "export API_KEY=$'correct-horse'\n",
        "export API_KEY=\"${API_KEY:-correct-horse}\"\n",
        "export API_KEY=${API_KEY:='correct-horse'}\n",
        "cat <<EOF > settings\nAPI_KEY=correct-horse\nEOF\n",
        "export API_KEY=\\\ncorrect-horse\n",
        "export API_KEY=correct-horse\r\n",
        "export API_KEY=\"correct-horse\n",
    ] {
        let (result, registry) = watch(script, LIMIT);
        result.unwrap();
        assert!(stops(&registry, "correct-horse"), "{script}");
    }
}

#[test]
fn each_line_of_a_long_value_stops_the_agent() {
    let (result, registry) = watch(
        "export SIGNING_KEY=\"-----BEGIN KEY-----\nfirstline+abc==\nsecondline\n-----END KEY-----\"\n",
        LIMIT,
    );
    result.unwrap();
    assert!(stops(&registry, "firstline+abc=="));
    assert!(stops(&registry, "secondline"));
    assert!(!stops(&registry, "-----BEGIN KEY-----"));
}

/// Under any name, and in any command.
#[test]
fn what_looks_like_a_credential_stops_the_agent() {
    for script in [
        "export DATABASE_URL=postgres://app:sunshine@localhost/app\n",
        "psql \"postgres://app:sunshine@localhost/app\"\n",
        "# was postgres://app:sunshine@localhost/app\n",
    ] {
        let (result, registry) = watch(script, LIMIT);
        result.unwrap();
        assert!(
            stops(&registry, "postgres://app:sunshine@localhost/app"),
            "{script}"
        );
    }
}

/// Ordinary scripts, code that ordinary files repeat, and checksums.
#[test]
fn ordinary_lines_stop_nothing() {
    let script = "use flake\nexport NODE_ENV=development\nexport GH_TOKEN=$(gh auth token)\n\
                  export API_KEY=\"$OTHER_NAME\"\nexport AUTH=`cat ~/.token-file`\n\
                  source_url \"https://example.com/direnvrc\" \
                  \"sha256-9f86d081884c7d659a2feaa0c55ad015a3bf4f1b=\"\n";
    let (result, registry) = watch(script, LIMIT);
    result.unwrap();
    for text in [script, "$(gh auth token)", "development", "OTHER_NAME"] {
        assert!(!stops(&registry, text), "{text}");
    }
}

#[test]
fn a_short_secret_is_refused_without_naming_its_value() {
    for script in [
        "use flake\nexport DB_PASSWORD=abc\n",
        "\nexport DB_PASSWORD='abc'\n",
        "\nMODE=dev DB_PASSWORD=abc run\n",
        "\nexport DB_PASSWORD=${DB_PASSWORD:-abc}\n",
        "\nexport NOTE='a # b' DB_PASSWORD=abc\n",
    ] {
        let (result, registry) = watch(script, LIMIT);
        let message = result.expect_err(script).to_string();
        assert!(message.contains("line 2"), "{message}");
        assert!(message.contains(".envrc"), "{message}");
        assert!(message.contains("DB_PASSWORD"), "{message}");
        assert!(!message.contains("abc"), "{message}");
        assert!(!stops(&registry, "abc"));
    }
}

#[test]
fn what_is_no_short_secret_is_accepted() {
    for script in [
        "export DB_PASSWORD=\n",
        "export DB_PASSWORD=\"\"\n",
        "export DB_PASSWORD=$PW\n",
        "export DB_PASSWORD=a$PW\n",
        "export USE_TOKEN=true\n",
        "# DB_PASSWORD=abc\n",
        "sort --key=2 names\n",
        "[[ $API_KEY == x ]]\n",
        "export TOKEN_PORT=80\n",
    ] {
        watch(script, LIMIT).0.expect(script);
    }
}

#[test]
fn too_many_values_are_refused() {
    let script = "export A_KEY=first-value\nexport B_KEY=second-value\n";
    let (result, registry) = watch(script, 1);
    let message = result.unwrap_err().to_string();
    assert!(message.contains("max_env_secrets"), "{message}");
    assert!(!stops(&registry, "first-value"));
    watch(script, 2).0.unwrap();
}

/// Values that overlap, names with no value on one line, and quotes and
/// expansions that never close must not
/// make reading a large file take long.
#[test]
fn hostile_files_are_read_soon() {
    for piece in [
        "KEY=\"$(\n",
        "KEY=\"$(",
        "$(\n",
        "KEY='",
        "KEY=`",
        "a=\"${",
        "KEY=",
        "KEY= ",
    ] {
        let script = format!("KEY=\"{}", piece.repeat(900_000 / piece.len()));
        let started = Instant::now();
        let _ = watch(&script, LIMIT);
        assert!(started.elapsed() < DEADLINE, "{piece}");
    }
}

/// The start of a value too long to read whole is still recognized.
#[test]
fn a_very_long_value_is_recognized_by_its_start() {
    let value = "é".repeat(MAX_VALUE_BYTES);
    let (result, registry) = watch(&format!("export API_KEY=x{value}\n"), LIMIT);
    result.unwrap();
    assert!(stops(&registry, &format!("x{value}")));
}

#[test]
fn a_missing_file_is_fine_and_a_link_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let mut registry = CanaryRegistry::new();
    watch_envrc(tmp.path(), &mut registry, LIMIT).unwrap();
    std::os::unix::fs::symlink("elsewhere", tmp.path().join(".envrc")).unwrap();
    watch_envrc(tmp.path(), &mut registry, LIMIT).unwrap_err();
}
