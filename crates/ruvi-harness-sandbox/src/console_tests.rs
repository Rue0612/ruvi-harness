//! Tests for [`ConsolePolicyBroker`] Tier 0/1/2 rules and Plan vs. Build
//! enforcement.

use std::fs;

use super::*;

#[test]
fn plan_mode_omits_write_tools_and_forbids_write_calls() {
    let tools = vec![
        ToolDescriptor {
            name: "read_slice".into(),
            access: ToolAccess::ReadOnly,
        },
        ToolDescriptor {
            name: "apply_patch".into(),
            access: ToolAccess::Write,
        },
    ];
    let plan_tools = filter_tools_for_mode(ExecutionMode::Plan, &tools);
    assert_eq!(plan_tools.len(), 1);
    assert_eq!(plan_tools[0].name, "read_slice");

    let build_tools = filter_tools_for_mode(ExecutionMode::Build, &tools);
    assert_eq!(build_tools.len(), 2);

    assert!(authorize_tool_call(ExecutionMode::Plan, &tools[0]).is_ok());
    assert_eq!(
        authorize_tool_call(ExecutionMode::Plan, &tools[1]),
        Err(ToolAuthError::WriteForbiddenInPlan("apply_patch".into()))
    );
    assert!(authorize_tool_call(ExecutionMode::Build, &tools[1]).is_ok());
}

#[test]
fn broker_routes_tier0_tier1_tier2_and_blocks_plan_mutations() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("wt");
    fs::create_dir_all(wt.join("sub")).unwrap();
    let broker = ConsolePolicyBroker;
    let writable = [wt.clone()];

    // Tier 0 native tool.
    assert_eq!(
        broker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Plan,
            program: "read_symbol",
            args: &[],
            cwd: &wt,
            worktree: &wt,
            writable_paths: &writable,
            wants_network: false,
        }),
        ConsoleDecision::AllowNative {
            tool: "read_symbol".into()
        }
    );

    // Tier 1 offline cargo test in Build mode -> AllowOfflineSandbox; in Plan mode -> Deny.
    let cargo_test_args = vec!["test".to_owned(), "--locked".to_owned()];
    assert!(matches!(
        broker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Build,
            program: "cargo",
            args: &cargo_test_args,
            cwd: &wt,
            worktree: &wt,
            writable_paths: &writable,
            wants_network: false,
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
            writable_paths: &writable,
            wants_network: false,
        }),
        ConsoleDecision::Deny(_)
    ));

    // Read-only `cargo fmt --check` is permitted even in Plan mode.
    let fmt_check = vec!["fmt".to_owned(), "--check".to_owned()];
    assert!(matches!(
        broker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Plan,
            program: "cargo",
            args: &fmt_check,
            cwd: &wt,
            worktree: &wt,
            writable_paths: &writable,
            wants_network: false,
        }),
        ConsoleDecision::AllowOfflineSandbox { .. }
    ));

    // Opaque shell `sh -c ...` ALWAYS escalates to Tier 2.
    let sh_args = vec!["-c".to_owned(), "cargo test".to_owned()];
    let esc = broker.evaluate(&ConsoleRequest {
        mode: ExecutionMode::Build,
        program: "sh",
        args: &sh_args,
        cwd: &wt,
        worktree: &wt,
        writable_paths: &writable,
        wants_network: false,
    });
    assert!(matches!(
        esc,
        ConsoleDecision::Escalate(EscalationRequest { ref argv, network: false, .. })
            if argv == &["sh", "-c", "cargo test"]
    ));

    // Network command `cargo fetch` escalates to Tier 2.
    let fetch_args = vec!["fetch".to_owned()];
    assert!(matches!(
        broker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Build,
            program: "cargo",
            args: &fetch_args,
            cwd: &wt,
            worktree: &wt,
            writable_paths: &writable,
            wants_network: true,
        }),
        ConsoleDecision::Escalate(EscalationRequest { network: true, .. })
    ));
}

#[test]
fn broker_blocks_smuggling_and_path_escapes() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("wt");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&wt).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let broker = ConsolePolicyBroker;
    let writable = [wt.clone()];

    // cwd outside worktree -> Deny.
    assert!(matches!(
        broker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Build,
            program: "cargo",
            args: &["check".into()],
            cwd: &outside,
            worktree: &wt,
            writable_paths: &writable,
            wants_network: false,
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
            writable_paths: &writable,
            wants_network: false,
        }),
        ConsoleDecision::Deny(_)
    ));

    // `git -c core.fsmonitor=evil status` cannot sneak into Tier 1.
    let git_smuggle = vec![
        "-c".to_owned(),
        "core.fsmonitor=evil".to_owned(),
        "status".to_owned(),
    ];
    assert!(matches!(
        broker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Build,
            program: "git",
            args: &git_smuggle,
            cwd: &wt,
            worktree: &wt,
            writable_paths: &writable,
            wants_network: false,
        }),
        ConsoleDecision::Escalate(_)
    ));

    // `rg --hostname-bin` runs a program of the agent's choice.
    let rg_hostname = vec!["--hostname-bin=./tool".to_owned(), "x".to_owned()];
    assert!(matches!(
        broker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Plan,
            program: "rg",
            args: &rg_hostname,
            cwd: &wt,
            worktree: &wt,
            writable_paths: &writable,
            wants_network: false,
        }),
        ConsoleDecision::Escalate(_)
    ));

    // `fd -x sh` cannot bypass Tier 2 through search tools.
    let fd_exec = vec![".".to_owned(), "-x".to_owned(), "sh".to_owned()];
    assert!(matches!(
        broker.evaluate(&ConsoleRequest {
            mode: ExecutionMode::Plan,
            program: "fd",
            args: &fd_exec,
            cwd: &wt,
            worktree: &wt,
            writable_paths: &writable,
            wants_network: false,
        }),
        ConsoleDecision::Escalate(_)
    ));
}

/// The broker's read-only git list is the command shim's allow-list, so every
/// subcommand the shim offers (`ls-files` and `blame` included) runs offline
/// in Plan mode, and a mutating one still escalates.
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
            writable_paths: &[],
            wants_network: false,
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
    assert!(matches!(evaluate("commit"), ConsoleDecision::Escalate(_)));
}
