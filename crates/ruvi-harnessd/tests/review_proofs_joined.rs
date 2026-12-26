//! `review/proofs` on the user's files with the agent's work joined in
//! (`docs/collective-design.md` §8, decision 0029). Needs bwrap, cargo,
//! clippy and rustfmt, so it runs in Linux CI and is skipped elsewhere.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harnessd::supervisor::{GlobalQuotas, Supervisor};
use serde_json::{Value, json};

/// The clash of harness #55 and #58, cut down: #55 gave `IndexerSandbox` a
/// field, and #58, written beside it, added a benchmark that builds one
/// without it. They share no line and no file, each was green alone, and
/// `main` broke when both were in.
const MANIFEST: &str = "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[[bench]]\nname = \"cartography\"\nharness = false\n";
const SANDBOX_BEFORE: &str = "/// Where the helper runs.\npub struct IndexerSandbox {\n    pub trampoline: String,\n    pub helper: String,\n}\n";
const SANDBOX_55: &str = "/// Where the helper runs.\npub struct IndexerSandbox {\n    pub bubblewrap: String,\n    pub trampoline: String,\n    pub helper: String,\n}\n";
const BENCH_BEFORE: &str = "fn main() {}\n";
const BENCH_58: &str = "use probe::IndexerSandbox;\n\nfn main() {\n    let sandbox = IndexerSandbox {\n        trampoline: String::new(),\n        helper: String::new(),\n    };\n    assert_eq!(sandbox.trampoline, sandbox.helper);\n}\n";
/// The user's own code, half written.
const HALF_WRITTEN: &str = "pub fn half( {\n";

/// Whether Zone C can run here; Linux CI must be able to.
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
        println!("skipped review_proofs_joined: bwrap is missing or not permitted");
    }
    works
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).expect("utf-8")
}

fn write(dir: &Path, path: &str, text: &str) {
    let file = dir.join(path);
    fs::create_dir_all(file.parent().expect("parent")).expect("dirs");
    fs::write(file, text).expect("write");
}

struct Fixture {
    repo: tempfile::TempDir,
    data: tempfile::TempDir,
    supervisor: Supervisor,
    id: String,
    worktree: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let repo = tempfile::tempdir().expect("repo dir");
        let data = tempfile::tempdir().expect("data dir");
        git(repo.path(), &["init", "-q", "-b", "main"]);
        write(repo.path(), "Cargo.toml", MANIFEST);
        write(repo.path(), "src/lib.rs", SANDBOX_BEFORE);
        write(repo.path(), "benches/cartography.rs", BENCH_BEFORE);
        git(repo.path(), &["add", "-A"]);
        git(repo.path(), &["commit", "-q", "--no-verify", "-m", "base"]);
        let supervisor = Supervisor::new(data.path(), GlobalQuotas::default())
            .with_trampoline(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")));
        let mut fx = Self {
            repo,
            data,
            supervisor,
            id: String::new(),
            worktree: PathBuf::new(),
        };
        let params = json!({ "repoPath": fx.repo.path(), "agent": "test" });
        let created = fx.call("worktree/new", &params);
        let worktree = &created["worktree"];
        worktree["id"].as_str().expect("id").clone_into(&mut fx.id);
        fx.worktree = PathBuf::from(worktree["path"].as_str().expect("path"));
        fx
    }

    fn call(&self, method: &str, params: &Value) -> Value {
        let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let answer = self.supervisor.handle_request(&request).expect("an answer");
        assert!(answer.get("error").is_none(), "{method}: {answer}");
        answer["result"].clone()
    }

    /// `review/prepare`, from `since` when an earlier review still waits.
    fn prepare(&self, since: Option<&Value>) -> Value {
        let mut params = json!({ "repoPath": self.repo.path(), "id": self.id });
        if let Some(since) = since {
            params["since"] = since.clone();
        }
        self.call("review/prepare", &params)
    }

    /// The gates node of `review/proofs` for `prepared`.
    fn gates(&self, prepared: &Value, open: &Value) -> Value {
        let answer = self.call(
            "review/proofs",
            &json!({
                "repoPath": self.repo.path(),
                "id": self.id,
                "base": prepared["base"],
                "head": prepared["head"],
                "open": open,
            }),
        );
        assert_eq!(answer["errors"], json!([]), "{answer}");
        let nodes = answer["nodes"].as_array().expect("nodes");
        let gates = nodes.iter().find(|node| node["id"] == "gates");
        gates.expect("the gates node").clone()
    }

    fn user_writes(&self, path: &str, text: &str) {
        write(self.repo.path(), path, text);
    }
}

fn body(node: &Value) -> &str {
    node["body"].as_str().expect("body")
}

/// Harness #55 is accepted and not committed, #58 is under review. The join
/// is clean and the proof is red, which neither shows alone. Undoing #55 by
/// hand makes it green again.
#[test]
fn harness_55_and_58_replayed_show_red() {
    if !zone_c_available() {
        return;
    }
    let fx = Fixture::new();
    write(&fx.worktree, "benches/cartography.rs", BENCH_58);
    let prepared = fx.prepare(None);
    let before = git(fx.repo.path(), &["count-objects", "-v"]);

    fx.user_writes("src/lib.rs", SANDBOX_55);
    let gates = fx.gates(&prepared, &json!([]));
    assert_eq!(gates["kind"], "risk", "{gates}");
    assert!(body(&gates).contains("failed"), "{gates}");
    assert!(!body(&gates).contains("without this change"), "{gates}");

    fx.user_writes("src/lib.rs", SANDBOX_BEFORE);
    let gates = fx.gates(&prepared, &json!([]));
    assert_eq!(gates["kind"], "tip", "{gates}");

    // Accepted in an open buffer that was not saved.
    let open = json!([{ "path": "src/lib.rs", "text": SANDBOX_55 }]);
    let gates = fx.gates(&prepared, &open);
    assert_eq!(gates["kind"], "risk", "{gates}");
    assert!(!body(&gates).contains("without this change"), "{gates}");

    let after = git(fx.repo.path(), &["count-objects", "-v"]);
    assert_eq!(after, before, "nothing was written to the project's Git");
    let worktrees = git(fx.repo.path(), &["worktree", "list", "--porcelain"]);
    let count = worktrees.matches("worktree ").count();
    assert_eq!(count, 2, "only the user's and the agent's: {worktrees}");
}

/// A failure of the user's own code is not blamed on the agent.
#[test]
fn what_already_failed_is_not_blamed_on_the_agent() {
    if !zone_c_available() {
        return;
    }
    let fx = Fixture::new();
    write(&fx.worktree, "benches/cartography.rs", BENCH_58);
    let prepared = fx.prepare(None);
    let mine = format!("{SANDBOX_BEFORE}\n{HALF_WRITTEN}");
    fx.user_writes("src/lib.rs", &mine);
    let gates = fx.gates(&prepared, &json!([]));
    assert_eq!(gates["kind"], "risk", "{gates}");
    let blamed = body(&gates).matches("also fails without this change");
    assert_eq!(blamed.count(), 3, "{gates}");
}

/// The review that waits before this one is part of what is tested, and
/// work that can't be joined is not tested at all.
#[test]
fn earlier_reviews_count_and_conflicts_stop_the_proof() {
    if !zone_c_available() {
        return;
    }
    let fx = Fixture::new();
    write(&fx.worktree, "src/lib.rs", SANDBOX_55);
    let first = fx.prepare(None);
    let bench = BENCH_58.replace(
        "IndexerSandbox {\n",
        "IndexerSandbox {\n        bubblewrap: String::new(),\n",
    );
    write(&fx.worktree, "benches/cartography.rs", &bench);
    let second = fx.prepare(Some(&first["head"]));
    assert_eq!(second["base"], first["head"]);
    let gates = fx.gates(&second, &json!([]));
    assert_eq!(gates["kind"], "tip", "{gates}");

    let clash = SANDBOX_BEFORE.replace("pub trampoline", "pub launcher");
    fx.user_writes("src/lib.rs", &clash);
    let gates = fx.gates(&first, &json!([]));
    assert_eq!(gates["title"], "Not tested", "{gates}");
    assert_eq!(gates["kind"], "risk", "{gates}");
    assert!(body(&gates).contains("src/lib.rs: "), "{gates}");
    assert!(fx.data.path().exists());
}
