//! Real Linux Landlock enforcement tests inside `ruvi-harness-sandbox`.
//!
//! Spawns this test binary itself in trampoline mode so `ruvi-harness-sandbox`
//! verifies kernel enforcement standalone without depending on `ruvi-harness`.

#![cfg(target_os = "linux")]

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Output};

use ruvi_harness_sandbox::{AgentSandbox, SANDBOX_FAILURE_EXIT};

const TRAMPOLINE_ENV: &str = "RUVI_SANDBOX_TEST_TRAMPOLINE";
const ARG_COUNT_ENV: &str = "RUVI_SANDBOX_TEST_ARG_COUNT";
const ARG_PREFIX_ENV: &str = "RUVI_SANDBOX_TEST_ARG_";

/// Child helper: when [`TRAMPOLINE_ENV`] is set, applies Landlock via
/// [`ruvi_harness_sandbox::exec::run`] and `exec`s the requested command.
#[test]
fn trampoline_probe() {
    if std::env::var_os(TRAMPOLINE_ENV).is_none() {
        return;
    }
    let count: usize = std::env::var(ARG_COUNT_ENV)
        .expect("arg count")
        .parse()
        .expect("valid count");
    let args: Vec<OsString> = (0..count)
        .map(|i| std::env::var_os(format!("{ARG_PREFIX_ENV}{i}")).expect("arg"))
        .collect();
    let code = ruvi_harness_sandbox::exec::run(args);
    std::process::exit(code);
}

fn run_confined(
    worktree: &Path,
    git_common_dir: &Path,
    tmp_dir: &Path,
    script: &str,
) -> Option<Output> {
    let path_var = std::env::var_os("PATH");
    let sandbox = AgentSandbox {
        worktree,
        git_common_dir,
        tmp_dir,
        path_var: path_var.as_deref(),
        home: None,
        network: false,
    };
    let mut trampoline_args = sandbox.policy().to_args();
    trampoline_args.extend([
        OsString::from("sh"),
        OsString::from("-c"),
        OsString::from(script),
    ]);

    let exe = std::env::current_exe().unwrap();
    let mut cmd = Command::new(exe);
    cmd.args(["--exact", "trampoline_probe", "--nocapture"])
        .current_dir(worktree)
        .env("LC_ALL", "C")
        .env("TMPDIR", tmp_dir)
        .env(TRAMPOLINE_ENV, "1")
        .env(ARG_COUNT_ENV, trampoline_args.len().to_string());
    for (i, arg) in trampoline_args.iter().enumerate() {
        cmd.env(format!("{ARG_PREFIX_ENV}{i}"), arg);
    }
    let out = cmd.output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.code() == Some(SANDBOX_FAILURE_EXIT) && stderr.contains("Landlock is not") {
        eprintln!("skipped: {stderr}");
        return None;
    }
    assert!(stderr.contains("landlock abi"), "{stderr}");
    Some(out)
}

#[test]
fn landlock_allows_worktree_writes_and_blocks_outside_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let worktree = tmp.path().join("worktree");
    let git_dir = tmp.path().join("git-ro");
    let agent_tmp = tmp.path().join("agent-tmp");
    let forbidden = tmp.path().join("forbidden");
    for dir in [&worktree, &git_dir, &agent_tmp, &forbidden] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(forbidden.join("secret.txt"), "untouched\n").unwrap();

    let Some(allowed) = run_confined(
        &worktree,
        &git_dir,
        &agent_tmp,
        &format!("echo ok > ok.txt && cat {}/HEAD", git_dir.display()),
    ) else {
        return;
    };
    assert!(allowed.status.success(), "{allowed:?}");
    assert_eq!(
        std::fs::read_to_string(worktree.join("ok.txt")).unwrap(),
        "ok\n"
    );

    let denied_attempts = [
        format!("echo pwn > {}/secret.txt", forbidden.display()),
        format!("cat {}/secret.txt", forbidden.display()),
        format!("echo pwn > {}/HEAD", git_dir.display()),
    ];
    for attempt in denied_attempts {
        let Some(out) = run_confined(&worktree, &git_dir, &agent_tmp, &attempt) else {
            return;
        };
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "must be denied: {attempt}");
        assert!(
            ["Permission denied", "Operation not permitted", "Read-only"]
                .iter()
                .any(|d| stderr.contains(d)),
            "{attempt}: {stderr}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(forbidden.join("secret.txt")).unwrap(),
        "untouched\n"
    );
}
