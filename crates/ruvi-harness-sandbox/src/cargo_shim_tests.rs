//! Tests for [`classify_cargo`]: every case guards the `cargo` shim against
//! reaching the network, another configuration or toolchain, or an output
//! path the daemon did not choose.

use super::*;

fn run(argv: &[&str]) -> (Vec<String>, CargoOutputKind) {
    match classify_cargo(argv) {
        CargoShimDecision::Run { args, output } => (args, output),
        CargoShimDecision::Deny { message } => panic!("expected run, got deny: {message}"),
    }
}

fn denied(argv: &[&str]) -> &'static str {
    match classify_cargo(argv) {
        CargoShimDecision::Deny { message } => message,
        CargoShimDecision::Run { args, .. } => panic!("expected deny, got run: {args:?}"),
    }
}

/// Compiler subcommands run offline with JSON messages inserted right after
/// the subcommand, so the agent's own arguments (and any `--`) follow intact.
#[test]
fn compiler_subcommands_run_offline_with_json() {
    for sub in CARGO_SHIM_JSON_SUBCOMMANDS {
        let (args, output) = run(&[sub, "-p", "collective", "--", "-D", "warnings"]);
        assert_eq!(
            args,
            [
                *sub,
                CARGO_SHIM_OFFLINE_ARG,
                CARGO_SHIM_JSON_ARG,
                "-p",
                "collective",
                "--",
                "-D",
                "warnings"
            ]
        );
        assert_eq!(output, CargoOutputKind::CompilerJson);
    }
}

/// `test` runs offline and keeps libtest text, with filters and harness
/// arguments passed through.
#[test]
fn test_runs_offline_as_libtest_text() {
    let (args, output) = run(&["test", "outputs", "--", "--nocapture"]);
    assert_eq!(
        args,
        [
            "test",
            CARGO_SHIM_OFFLINE_ARG,
            "outputs",
            "--",
            "--nocapture"
        ]
    );
    assert_eq!(output, CargoOutputKind::TestText);
}

/// `fmt` only checks: without `--check` it would rewrite files, and rustfmt's
/// own options after `--` can write files or read other configuration.
#[test]
fn fmt_only_checks() {
    assert_eq!(
        run(&["fmt", "--all", "--check"]),
        (
            vec!["fmt".to_owned(), "--all".to_owned(), "--check".to_owned()],
            CargoOutputKind::Plain
        )
    );
    assert_eq!(denied(&["fmt"]), DENY_FMT_WRITE);
    assert_eq!(denied(&["fmt", "--", "--check"]), DENY_FMT_WRITE);
    assert_eq!(
        denied(&["fmt", "--check", "--", "--emit", "files"]),
        DENY_UNSAFE_ARG
    );
}

/// Subcommands that reach the network or edit manifests get their own line.
#[test]
fn network_subcommands_are_denied() {
    for sub in CARGO_SHIM_NETWORK_SUBCOMMANDS {
        assert_eq!(denied(&[sub]), DENY_NETWORK, "{sub}");
    }
}

/// Anything not on the allow-list is denied, including `run`, which would
/// execute the agent's program outside the console policy.
#[test]
fn unknown_and_empty_are_denied() {
    assert_eq!(denied(&["run"]), DENY_UNKNOWN);
    assert_eq!(denied(&["bench"]), DENY_UNKNOWN);
    assert_eq!(
        denied(&["build"]),
        DENY_UNKNOWN,
        "Tier 2 in the console broker"
    );
    assert_eq!(denied(&[]), DENY_EMPTY);
}

/// Global options and toolchain overrides come before the subcommand and can
/// pick another configuration, directory or toolchain.
#[test]
fn global_options_and_toolchains_are_denied() {
    for argv in [
        &["+nightly", "check"][..],
        &["--config", "x=1", "check"],
        &["-C", "/elsewhere", "check"],
        &["-Zunstable-options", "check"],
    ] {
        assert_eq!(denied(argv), DENY_GLOBAL_OPTION, "{argv:?}");
    }
}

/// Options that move configuration, manifest or output are denied in both
/// spellings; the same words after `--` belong to the harness and pass.
#[test]
fn unsafe_options_are_denied_before_the_separator() {
    for argv in [
        &["check", "--config", "build.rustflags=[]"][..],
        &["check", "--config=net.offline=false"],
        &["check", "--manifest-path", "/elsewhere/Cargo.toml"],
        &["test", "--target-dir=/tmp/out"],
        &["check", "--message-format", "short"],
        &["clippy", "-Z", "unstable-options"],
        &["check", "-qZunstable-options"],
    ] {
        assert_eq!(denied(argv), DENY_UNSAFE_ARG, "{argv:?}");
    }
    let (args, _) = run(&["test", "--", "--config"]);
    assert_eq!(args.last().map(String::as_str), Some("--config"));
}

/// A NUL byte could truncate an argument when passed to the kernel.
#[test]
fn nul_bytes_are_denied() {
    assert_eq!(denied(&["check", "-p", "a\0b"]), DENY_NUL);
}
