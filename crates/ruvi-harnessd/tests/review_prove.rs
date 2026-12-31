//! `review/prove` end to end: git writes the test of a problem into a scratch
//! worktree and Zone C runs it on the new code and on the old one
//! (`docs/reviewer-design.md` §5). Needs Ruvi's service and cargo, so it runs
//! in Linux CI and is skipped elsewhere.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harnessd::supervisor::{GlobalQuotas, Supervisor};
use serde_json::{Value, json};

mod service;

const MANIFEST: &str = "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const LIB: &str = "src/lib.rs";
const GONE: &str = "src/gone.rs";
const LIB_OLD: &str = "#![deny(warnings)]\n\npub fn half(n: u32) -> u32 {\n    n / 2\n}\n";
const LIB_NEW: &str = "#![deny(warnings)]\n\npub fn half(n: u32) -> u32 {\n    n / 3\n}\n\npub fn twice(n: u32) -> u32 {\n    n + 2\n}\n";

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

fn call(supervisor: &Supervisor, method: &str, params: &Value) -> Value {
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    supervisor.handle_request(&request).expect("an answer")
}

#[test]
fn a_test_runs_on_both_sides_of_the_change() {
    if !service::is_there("review_prove") {
        return;
    }
    let repo_dir = tempfile::tempdir().expect("repo dir");
    let data_dir = tempfile::tempdir().expect("data dir");
    let repo = repo_dir.path();
    git(repo, &["init", "-q", "-b", "main"]);
    fs::create_dir(repo.join("src")).expect("src");
    fs::write(repo.join("Cargo.toml"), MANIFEST).expect("manifest");
    fs::write(repo.join(LIB), LIB_OLD).expect("lib");
    fs::write(repo.join(GONE), "").expect("a file to delete");
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "--no-verify", "-m", "base"]);
    let supervisor = Supervisor::new(data_dir.path(), GlobalQuotas::default())
        .with_own_program(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")));
    let created = call(
        &supervisor,
        "worktree/new",
        &json!({ "repoPath": repo, "agent": "test" }),
    );
    let worktree = &created["result"]["worktree"];
    let id = worktree["id"].as_str().expect("id");
    let path = PathBuf::from(worktree["path"].as_str().expect("path"));
    fs::write(path.join(LIB), LIB_NEW).expect("new lib");
    fs::remove_file(path.join(GONE)).expect("delete a file");
    let agent = json!({ "repoPath": repo, "id": id });
    let prepared = call(&supervisor, "review/prepare", &agent);
    let commits = &prepared["result"];
    let test = |test: &str| json!({ "path": LIB, "test": test });
    let mut params = json!({
        "repoPath": repo, "id": id, "base": commits["base"], "head": commits["head"],
        "tests": [
            test("assert_eq!(half(6), 3);\n"),
            test("assert_eq!(twice(5), 10);\n"),
            test("assert_eq!(half(1), 1);\n"),
            test("assert_eq!(half(0), 0);\n"),
            test("this is no Rust\n"),
        ],
    });

    let answer = call(&supervisor, "review/prove", &params);

    let failed = "assert_eq!(half(6), 3); (left: 2, right: 3)";
    let results = answer["result"]["results"].as_array().expect("results");
    let outcomes: Vec<&Value> = results.iter().map(|r| &r["outcome"]).collect();
    assert_eq!(
        outcomes,
        [
            "failsNow",
            "failsOnNew",
            "notFromChange",
            "passes",
            "unproven"
        ],
        "{answer}"
    );
    assert_eq!(results[0]["failed"], failed, "{answer}");
    assert_eq!(answer["result"]["errors"], json!([]), "{answer}");
    assert_eq!(fs::read_to_string(path.join(LIB)).expect("lib"), LIB_NEW);

    // A problem in a file that the change deletes stops no other test.
    params["tests"] = json!([
        { "path": GONE, "test": "x();" },
        test("assert_eq!(half(6), 3);\n"),
    ]);
    let answer = call(&supervisor, "review/prove", &params);
    let results = &answer["result"]["results"];
    assert_eq!(results[0]["outcome"], "unproven", "{answer}");
    assert_eq!(results[1]["outcome"], "failsNow", "{answer}");

    // The map was closed before the tests began.
    call(
        &supervisor,
        "review/proofs_stop",
        &json!({ "run": "closed" }),
    );
    params["run"] = json!("closed");
    let stopped = call(&supervisor, "review/prove", &params);
    assert!(stopped["error"].is_object(), "{stopped}");
    assert!(
        stopped["error"]["message"]
            .as_str()
            .unwrap()
            .contains("stopped")
    );

    params["run"] = Value::Null;
    params["tests"] = json!([{ "path": "../lib.rs", "test": "x();" }]);
    let refused = call(&supervisor, "review/prove", &params);
    assert!(refused["error"].is_object(), "{refused}");
}
