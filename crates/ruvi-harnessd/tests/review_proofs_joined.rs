//! `review/proofs` on the user's files with the agent's work joined in
//! (`docs/collective-design.md` §8, decision 0029). Needs Ruvi's service, cargo,
//! clippy and rustfmt, so it runs in Linux CI and is skipped elsewhere.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harnessd::chats::{Chat, ChatKey, Chats, Talk, WhyUnread, WorksFor};
use ruvi_harnessd::supervisor::{GlobalQuotas, Supervisor};
use serde_json::{Value, json};

mod service;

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
            .with_own_program(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")));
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

    /// Keeps a chat for the agent, as one that a chat started has.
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

    /// The user finished the review that ends at `head`.
    fn user_is_done(&self, head: &Value) {
        let chats = Chats::new(self.data.path());
        let repo = self.repo.path().canonicalize().expect("repo");
        let hold = chats.hold(&ChatKey::new(&repo, &self.id).expect("key"));
        let chat = Chat {
            id: self.id.clone(),
            backend: "test".to_owned(),
            session_id: "s-1".to_owned(),
            title: None,
            last_used: 0,
            remade: false,
            reviewed: head.as_str().map(str::to_owned),
            reviewed_test: false,
            model: None,
            unread: false,
            why_unread: WhyUnread::default(),
            memory: 0,
            opened: None,
            works_for: WorksFor::default(),
            talk: Talk::default(),
            plan_task: None,
        };
        chats.store(&hold.expect("hold"), &chat).expect("chat");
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
    if !service::is_there("review_proofs_joined") {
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
    assert_eq!(count, 1, "only the user's: {worktrees}");
}

/// A failure of the user's own code is not blamed on the agent.
#[test]
fn what_already_failed_is_not_blamed_on_the_agent() {
    if !service::is_there("review_proofs_joined") {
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
    if !service::is_there("review_proofs_joined") {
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

/// Harness #55 went to a pull request, so the project's folder lacks it. The
/// next work of the same chat uses it, and is proven with it. Once the folder
/// has it, after a merge and a pull, it doesn't count twice.
#[test]
fn code_in_the_chats_pull_request_counts() {
    if !service::is_there("review_proofs_joined") {
        return;
    }
    let fx = Fixture::new();
    fx.user_is_done(&Value::Null);
    write(&fx.worktree, "src/lib.rs", SANDBOX_55);
    let first = fx.prepare(None);
    assert_eq!(first["pullRequest"], Value::Null);
    let sent = json!({
        "branch": "ruvi/bubblewrap", "commit": "c".repeat(40), "ticket": "t-1",
        "files": [{ "path": "src/lib.rs", "before": SANDBOX_BEFORE, "after": SANDBOX_55 }],
    });
    let params = json!({
        "repoPath": fx.repo.path(), "id": fx.id, "head": first["head"], "pullRequest": sent,
    });
    fx.call("chat/reviewed", &params);
    let bench = BENCH_58.replace(
        "IndexerSandbox {\n",
        "IndexerSandbox {\n        bubblewrap: String::new(),\n",
    );
    write(&fx.worktree, "benches/cartography.rs", &bench);
    let second = fx.prepare(None);
    assert_eq!(second["pullRequest"], sent);
    let gates = fx.gates(&second, &json!([]));
    assert_eq!(gates["kind"], "tip", "{gates}");

    // The user's own edit elsewhere in that file stays theirs.
    let mine = format!("{SANDBOX_BEFORE}\n/// Mine.\npub struct Mine;\n");
    fx.user_writes("src/lib.rs", &mine);
    assert_eq!(fx.prepare(None)["pullRequest"], sent);
    let gates = fx.gates(&second, &json!([]));
    assert_eq!(gates["kind"], "tip", "{gates}");

    let merged = format!("{SANDBOX_55}\n/// Mine.\npub struct Mine;\n");
    fx.user_writes("src/lib.rs", &merged);
    let gates = fx.gates(&second, &json!([]));
    assert_eq!(gates["kind"], "tip", "{gates}");
    assert_eq!(fx.prepare(None)["pullRequest"]["files"], json!([]));
    assert_eq!(fx.prepare(None)["pullRequest"], Value::Null);
}

/// The user rejected the first version, and the agent did the lines again:
/// what the review shows is what is tested.
#[test]
fn a_rejected_change_done_again_is_tested() {
    if !service::is_there("review_proofs_joined") {
        return;
    }
    let fx = Fixture::new();
    let version = |name: &str| SANDBOX_BEFORE.replace("pub trampoline", name);
    write(&fx.worktree, "src/lib.rs", &version("pub launcher"));
    let rejected = fx.prepare(None);
    fx.user_is_done(&rejected["head"]);
    write(&fx.worktree, "src/lib.rs", &version("pub starter"));
    let prepared = fx.prepare(None);
    assert_eq!(prepared["base"], rejected["head"]);
    let gates = fx.gates(&prepared, &json!([]));
    assert_ne!(gates["title"], "Not tested", "{gates}");
}
