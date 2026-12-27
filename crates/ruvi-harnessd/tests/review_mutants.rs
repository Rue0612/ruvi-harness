//! `review/mutants` end to end: the parser helper suggests broken bodies,
//! git writes each one into a scratch worktree and Zone C runs the tests that
//! reach the function (`docs/reviewer-design.md` §3). Needs bwrap and cargo,
//! so it runs in Linux CI and is skipped elsewhere.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harnessd::supervisor::{GlobalQuotas, Supervisor};
use serde_json::{Value, json};

const MANIFEST: &str = "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const LIB_OLD: &str = "#[cfg(test)]\nmod lib_tests;\n";
/// `is_even` is tested both ways; the test of `is_small` only tries a small
/// number, so answering `true` goes unnoticed.
const LIB_NEW: &str = "#![deny(warnings)]\n\npub fn is_even(n: u32) -> bool {\n    n % 2 == 0\n}\n\npub fn is_small(n: u32) -> bool {\n    n < 10\n}\n\n#[cfg(test)]\nmod lib_tests;\n";
const TESTS_NEW: &str = "use super::{is_even, is_small};\n\n#[test]\nfn evens() {\n    assert!(is_even(2));\n    assert!(!is_even(3));\n}\n\n#[test]\nfn smalls() {\n    assert!(is_small(1));\n}\n";

/// Whether Zone C can run here; Linux CI must be able to, so there a
/// missing `bwrap` fails the test instead of skipping it.
fn zone_c_available() -> bool {
    let works = Command::new("bwrap")
        .args(["--unshare-all", "--ro-bind", "/", "/", "true"])
        .status()
        .is_ok_and(|s| s.success());
    if !works {
        assert!(
            std::env::var_os("GITHUB_ACTIONS").is_none(),
            "bwrap must work in CI"
        );
        println!("skipped review_mutants: bwrap is missing or not permitted");
    }
    works
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

fn write(dir: &Path, path: &str, text: &str) {
    let file = dir.join(path);
    fs::create_dir_all(file.parent().expect("parent")).expect("dirs");
    fs::write(file, text).expect("write");
}

fn call(supervisor: &Supervisor, method: &str, params: &Value) -> Value {
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    supervisor.handle_request(&request).expect("an answer")
}

/// The build directories of a review (`target-*`), anywhere under `dir`.
fn builds(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if name.to_string_lossy().starts_with("target-") {
            found.push(path);
        } else if entry.file_type().unwrap().is_dir() {
            found.extend(builds(&path));
        }
    }
    found
}

#[test]
fn the_function_whose_test_is_weak_is_the_one_reported() {
    if !zone_c_available() {
        return;
    }
    let repo_dir = tempfile::tempdir().expect("repo dir");
    let data_dir = tempfile::tempdir().expect("data dir");
    let repo = repo_dir.path().to_path_buf();
    git(&repo, &["init", "-q", "-b", "main"]);
    write(&repo, "Cargo.toml", MANIFEST);
    write(&repo, "src/lib.rs", LIB_OLD);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "--no-verify", "-m", "base"]);
    let supervisor = Supervisor::new(data_dir.path(), GlobalQuotas::default())
        .with_trampoline(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")));
    let created = call(
        &supervisor,
        "worktree/new",
        &json!({ "repoPath": repo, "agent": "test" }),
    );
    let worktree = &created["result"]["worktree"];
    let id = worktree["id"].as_str().expect("id");
    let path = PathBuf::from(worktree["path"].as_str().expect("path"));
    write(&path, "src/lib.rs", LIB_NEW);
    write(&path, "src/lib_tests.rs", TESTS_NEW);
    let prepared = call(
        &supervisor,
        "review/prepare",
        &json!({ "repoPath": repo, "id": id }),
    );
    let result = &prepared["result"];
    let params = json!({
        "repoPath": repo, "id": id, "base": result["base"], "head": result["head"],
    });

    let answer = call(&supervisor, "review/mutants", &params);

    let result = &answer["result"];
    assert_eq!(result["errors"], json!([]), "{answer}");
    let risky: Vec<(&str, bool)> = result["results"]
        .as_array()
        .unwrap_or_else(|| panic!("{answer}"))
        .iter()
        .map(|r| (r["name"].as_str().unwrap(), r["risk"] == true))
        .collect();
    assert_eq!(risky, [("is_even", false), ("is_small", true)], "{answer}");
    assert!(
        result["summary"].as_str().unwrap().contains("is_small"),
        "{answer}"
    );
    assert_eq!(builds(data_dir.path()), [] as [PathBuf; 0]);
}
