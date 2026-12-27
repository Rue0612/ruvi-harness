//! `review/proofs` end to end: an agent changes a function and its test,
//! and the daemon proves the test on scratch worktrees in Zone C, then runs
//! the three gates (`docs/test-proofs-design.md`). Needs bwrap, cargo,
//! clippy and rustfmt, so it runs in Linux CI and is skipped elsewhere.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harnessd::supervisor::{GlobalQuotas, Supervisor};
use serde_json::{Value, json};

const MANIFEST: &str = "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const LIB_OLD: &str = "pub fn answer() -> u32 {\n    42\n}\n\n#[cfg(test)]\nmod lib_tests;\n";
const LIB_NEW: &str = "pub fn answer() -> u32 {\n    43\n}\n\n#[cfg(test)]\nmod lib_tests;\n";
const TESTS_OLD: &str =
    "use super::answer;\n\n#[test]\nfn answers() {\n    assert_eq!(answer(), 42);\n}\n";
/// `answers` now fails on the old code; `stays_positive` passes on both.
const TESTS_NEW: &str = "use super::answer;\n\n#[test]\nfn answers() {\n    assert_eq!(answer(), 43);\n}\n\n#[test]\nfn stays_positive() {\n    assert!(answer() > 0);\n}\n";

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
        println!("skipped review_proofs: bwrap is missing or not permitted");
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

fn node<'a>(nodes: &'a [Value], id: &str) -> &'a Value {
    nodes
        .iter()
        .find(|n| n["id"] == id)
        .unwrap_or_else(|| panic!("{id} in {nodes:?}"))
}

/// The changed test that fails on the old code is a Red→Green proof, the
/// one that passes on both is a risk ("No proof"), and the gates pass.
#[test]
fn proofs_and_gates_of_an_agents_change() {
    if !zone_c_available() {
        return;
    }
    let repo_dir = tempfile::tempdir().expect("repo dir");
    let data_dir = tempfile::tempdir().expect("data dir");
    let repo = repo_dir.path().to_path_buf();
    git(&repo, &["init", "-q", "-b", "main"]);
    write(&repo, "Cargo.toml", MANIFEST);
    write(&repo, "src/lib.rs", LIB_OLD);
    write(&repo, "src/lib_tests.rs", TESTS_OLD);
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
    let answer = call(&supervisor, "review/proofs", &params);
    let nodes = answer["result"]["nodes"]
        .as_array()
        .unwrap_or_else(|| panic!("{answer}"));
    let proved = node(nodes, "sym:src/lib_tests.rs:answers:fn");
    assert!(
        proved["title"].as_str().unwrap().ends_with("Red→Green"),
        "{proved}\nanswer={answer}"
    );
    assert_eq!(proved["kind"], "tip", "{proved}\nanswer={answer}");
    let unproved = node(nodes, "sym:src/lib_tests.rs:stays_positive:fn");
    assert_eq!(unproved["kind"], "risk", "{unproved}\nanswer={answer}");
    let gates = node(nodes, "gates");
    assert_eq!(gates["kind"], "tip", "{gates}\nanswer={answer}");
    assert_eq!(answer["result"]["errors"], json!([]), "{answer}");
    let summary = &answer["result"]["summary"];
    assert_eq!(summary["red_green"], 1, "{answer}");
    assert_eq!(summary["no_proof"], 1, "{answer}");
    let records = answer["result"]["proofs"].as_array().expect("proofs");
    assert!(
        records
            .iter()
            .any(|r| r["qualname"] == "answers" && r["result"] == "red_green")
    );
    assert_eq!(builds(data_dir.path()), [] as [PathBuf; 0]);
}
