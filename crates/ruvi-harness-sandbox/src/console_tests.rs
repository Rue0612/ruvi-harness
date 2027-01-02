//! Tests for [`ConsolePolicyBroker`] Tier 1 rules and Plan vs. Build
//! enforcement.

use std::fs;

use super::*;

#[test]
fn broker_enforces_tier1_cargo_and_plan_mode() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("wt");
    fs::create_dir_all(wt.join("sub")).unwrap();
    let broker = ConsolePolicyBroker;

    // Tier 1 offline cargo test in Build mode -> AllowOfflineSandbox; in Plan mode -> Deny.
    let cargo_test_args = vec!["test".to_owned(), "--locked".to_owned()];
    assert!(matches!(
        broker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Build,
            program: "cargo",
            args: &cargo_test_args,
            cwd: &wt,
            worktree: &wt,
        }),
        ConsoleDecision::AllowOfflineSandbox { .. }
    ));
    assert!(matches!(
        broker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Plan,
            program: "cargo",
            args: &cargo_test_args,
            cwd: &wt,
            worktree: &wt,
        }),
        ConsoleDecision::Deny(_)
    ));

    // Read-only `cargo fmt --check` and `cargo metadata` are permitted even in Plan mode.
    for args in [
        vec!["fmt".to_owned(), "--check".to_owned()],
        vec!["metadata".to_owned()],
    ] {
        assert!(matches!(
            broker.evaluate(&ConsoleRequest {
                mode: ExecutionMode::Plan,
                program: "cargo",
                args: &args,
                cwd: &wt,
                worktree: &wt,
            }),
            ConsoleDecision::AllowOfflineSandbox { .. }
        ));
    }

    // Disallowed cargo subcommands, bare invocations, leading flags, and unsafe options -> Deny.
    for args in [
        vec![],
        vec!["fetch".to_owned()],
        vec!["+nightly".to_owned(), "check".to_owned()],
        vec!["--version".to_owned()],
        vec![
            "check".to_owned(),
            "--config".to_owned(),
            "build.rustc-wrapper=\"sh\"".to_owned(),
        ],
        vec!["check".to_owned(), "-Zunstable-options".to_owned()],
    ] {
        assert!(
            matches!(
                broker.evaluate(&ConsoleRequest {
                    mode: ExecutionMode::Build,
                    program: "cargo",
                    args: &args,
                    cwd: &wt,
                    worktree: &wt,
                }),
                ConsoleDecision::Deny(_)
            ),
            "expected Deny for cargo {args:?}"
        );
    }

    // Non-allowlisted and path-qualified programs are always denied.
    for program in [
        "sh",
        "rg",
        "fd",
        "rustfmt",
        "pytest",
        "read_symbol",
        "/usr/bin/cargo",
        "/usr/bin/git",
        "./cargo",
        "../cargo",
    ] {
        assert!(
            matches!(
                broker.evaluate(&ConsoleRequest {
                    mode: ExecutionMode::Build,
                    program,
                    args: &["status".to_owned()],
                    cwd: &wt,
                    worktree: &wt,
                }),
                ConsoleDecision::Deny(_)
            ),
            "expected Deny for program `{program}`"
        );
    }
}

#[test]
fn broker_blocks_smuggling_and_path_escapes() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("wt");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&wt).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let broker = ConsolePolicyBroker;

    // cwd outside worktree -> Deny.
    assert!(matches!(
        broker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Build,
            program: "cargo",
            args: &["check".into()],
            cwd: &outside,
            worktree: &wt,
        }),
        ConsoleDecision::Deny(_)
    ));

    // `cargo test --manifest-path ../outside/Cargo.toml` -> Deny.
    let bad_manifest = vec![
        "test".to_owned(),
        "--manifest-path".to_owned(),
        "../outside/Cargo.toml".to_owned(),
    ];
    assert!(matches!(
        broker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Build,
            program: "cargo",
            args: &bad_manifest,
            cwd: &wt,
            worktree: &wt,
        }),
        ConsoleDecision::Deny(_)
    ));

    // Null bytes in program or args -> Deny.
    assert!(matches!(
        broker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Build,
            program: "cargo\0",
            args: &["check".into()],
            cwd: &wt,
            worktree: &wt,
        }),
        ConsoleDecision::Deny(_)
    ));
    assert!(matches!(
        broker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Build,
            program: "git",
            args: &["status\0".into()],
            cwd: &wt,
            worktree: &wt,
        }),
        ConsoleDecision::Deny(_)
    ));

    // `git -c core.fsmonitor=evil status` and forbidden git flags -> Deny.
    for git_args in [
        vec![],
        vec![
            "-c".to_owned(),
            "core.fsmonitor=evil".to_owned(),
            "status".to_owned(),
        ],
        vec!["diff".to_owned(), "--ext-diff".to_owned()],
    ] {
        assert!(
            matches!(
                broker.evaluate(&ConsoleRequest {
                    mode: ExecutionMode::Build,
                    program: "git",
                    args: &git_args,
                    cwd: &wt,
                    worktree: &wt,
                }),
                ConsoleDecision::Deny(_)
            ),
            "expected Deny for git {git_args:?}"
        );
    }
}

/// The broker's read-only git list is the command shim's allow-list, so every
/// subcommand the shim offers (`ls-files` and `blame` included) runs offline
/// in Plan mode, and a mutating one is denied.
#[test]
fn broker_allows_every_git_subcommand_the_shim_offers() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path();
    let evaluate = |subcommand: &str| {
        ConsolePolicyBroker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Plan,
            program: "git",
            args: &[subcommand.to_owned()],
            cwd: wt,
            worktree: wt,
        })
    };
    for subcommand in crate::git_shim::GIT_SHIM_ALLOWED_SUBCOMMANDS {
        assert!(
            matches!(
                evaluate(subcommand),
                ConsoleDecision::AllowOfflineSandbox { .. }
            ),
            "{subcommand}"
        );
    }
    assert!(matches!(evaluate("commit"), ConsoleDecision::Deny(_)));
}

#[test]
fn execution_mode_serde_round_trips_and_rejects_invalid_values() {
    #[derive(serde::Deserialize, Debug, PartialEq, Eq)]
    struct OptionalField {
        #[serde(default)]
        mode: Option<ExecutionMode>,
    }

    for (mode, json) in [
        (ExecutionMode::Plan, "\"plan\""),
        (ExecutionMode::Build, "\"build\""),
    ] {
        assert_eq!(serde_json::to_string(&mode).unwrap(), json);
        assert_eq!(serde_json::from_str::<ExecutionMode>(json).unwrap(), mode);
    }

    assert_eq!(
        serde_json::from_str::<Option<ExecutionMode>>("null").unwrap(),
        None
    );
    assert_eq!(
        serde_json::from_str::<Option<ExecutionMode>>("\"plan\"").unwrap(),
        Some(ExecutionMode::Plan)
    );
    assert_eq!(
        serde_json::from_str::<Option<ExecutionMode>>("\"build\"").unwrap(),
        Some(ExecutionMode::Build)
    );

    assert_eq!(
        serde_json::from_str::<OptionalField>("{}").unwrap().mode,
        None
    );
    assert_eq!(
        serde_json::from_str::<OptionalField>("{\"mode\":null}")
            .unwrap()
            .mode,
        None
    );
    assert_eq!(
        serde_json::from_str::<OptionalField>("{\"mode\":\"plan\"}")
            .unwrap()
            .mode,
        Some(ExecutionMode::Plan)
    );

    for invalid in ["\"Plan\"", "\"Build\"", "\"unknown\"", "\"\""] {
        let err = serde_json::from_str::<ExecutionMode>(invalid)
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown variant"), "{invalid}: {err}");
        assert!(err.contains("`plan`"), "{invalid}: {err}");
        assert!(err.contains("`build`"), "{invalid}: {err}");
    }
}
