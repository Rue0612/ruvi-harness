//! `review/prepare` end to end: an agent worktree's changes become a review
//! plan read through the confined git reader. When the installed git is
//! below the reader's version floor, the refusal is what gets checked.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harnessd::chats::{Chat, ChatKey, Chats, Talk, WhyUnread, WorksFor};
use ruvi_harnessd::review::text_sha256;
use ruvi_harnessd::supervisor::{GlobalQuotas, INVALID_PARAMS, REVIEW_ERROR, Supervisor};
use serde_json::{Value, json};

mod service;

const OLD_RS: &str = "pub fn answer() -> u32 { 42 }\n";
const NEW_RS: &str = "pub fn answer() -> u32 { 43 }\n";
const ADDED_MD: &str = "# Notes\n";
const HIDDEN_MD: &str = "# Odd\na\u{200b}b\n";
const GONE_TXT: &str = "bye\n";
const MACROS_TOML: &str =
    "[package]\nname = \"macros\"\nversion = \"0.1.0\"\n[lib]\nproc-macro = true\n";
const BINARY: &[u8] = b"\x00\x01\x02";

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
    String::from_utf8(output.stdout)
        .expect("utf8")
        .trim()
        .to_owned()
}

fn write(dir: &Path, path: &str, contents: &[u8]) {
    let file = dir.join(path);
    fs::create_dir_all(file.parent().expect("parent")).expect("dirs");
    fs::write(file, contents).expect("write");
}

struct Fixture {
    _repo: tempfile::TempDir,
    data: tempfile::TempDir,
    repo: PathBuf,
    supervisor: Supervisor,
}

impl Fixture {
    fn new() -> Self {
        let repo_dir = tempfile::tempdir().expect("repo dir");
        let data_dir = tempfile::tempdir().expect("data dir");
        let repo = repo_dir.path().to_path_buf();
        git(&repo, &["init", "-q", "-b", "main"]);
        write(&repo, "src/lib.rs", OLD_RS.as_bytes());
        write(&repo, "gone.txt", GONE_TXT.as_bytes());
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "--no-verify", "-m", "base"]);
        let supervisor = Supervisor::new(data_dir.path(), GlobalQuotas::default())
            .with_own_program(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")));
        Self {
            _repo: repo_dir,
            data: data_dir,
            repo,
            supervisor,
        }
    }

    fn call(&self, method: &str, params: &Value) -> Value {
        let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        self.supervisor.handle_request(&request).expect("an answer")
    }

    fn new_worktree(&self) -> (String, PathBuf) {
        let answer = self.call(
            "worktree/new",
            &json!({ "repoPath": self.repo, "agent": "test" }),
        );
        let worktree = &answer["result"]["worktree"];
        let id = worktree["id"].as_str().expect("id").to_owned();
        let path = PathBuf::from(worktree["path"].as_str().expect("path"));
        (id, path)
    }

    fn prepare(&self, id: &str, since: Option<&str>) -> Value {
        let mut params = json!({ "repoPath": self.repo, "id": id });
        if let Some(since) = since {
            params["since"] = json!(since);
        }
        self.call("review/prepare", &params)
    }
}

/// The plan of `answer`, or `None` when the reader refused this git.
fn plan_or_skip(answer: &Value) -> Option<&Value> {
    if !service::is_there("review_prepare") {
        return None;
    }
    if let Some(error) = answer.get("error") {
        let message = error["message"].as_str().unwrap_or_default();
        assert_eq!(error["code"], REVIEW_ERROR, "{answer}");
        assert!(
            message.contains("version floor") || message.contains("git"),
            "{answer}"
        );
        eprintln!("skipping: {message}");
        return None;
    }
    Some(&answer["result"]["plan"])
}

#[test]
fn the_agents_changes_become_a_plan() {
    let fx = Fixture::new();
    let (id, worktree) = fx.new_worktree();
    write(&worktree, "src/lib.rs", NEW_RS.as_bytes());
    write(&worktree, "docs/notes.md", ADDED_MD.as_bytes());
    write(&worktree, "docs/odd.md", HIDDEN_MD.as_bytes());
    write(&worktree, "macros/Cargo.toml", MACROS_TOML.as_bytes());
    write(&worktree, "macros/src/lib.rs", OLD_RS.as_bytes());
    write(&worktree, "logo.bin", BINARY);
    fs::remove_file(worktree.join("gone.txt")).expect("remove");
    let answer = fx.prepare(&id, None);
    let Some(plan) = plan_or_skip(&answer) else {
        return;
    };
    let base_blob = git(&fx.repo, &["rev-parse", "HEAD:src/lib.rs"]);
    let gone_blob = git(&fx.repo, &["rev-parse", "HEAD:gone.txt"]);
    assert_eq!(
        answer["result"]["base"],
        git(&fx.repo, &["rev-parse", "HEAD"])
    );
    let changes = plan["changes"].as_array().expect("changes");
    let by_path = |path: &str| {
        changes
            .iter()
            .find(|c| c["path"] == path)
            .unwrap_or_else(|| panic!("{path} in {plan}"))
    };
    assert_eq!(by_path("src/lib.rs")["text"], NEW_RS);
    assert_eq!(by_path("src/lib.rs")["base"], base_blob.as_str());
    assert_eq!(by_path("src/lib.rs")["baseSha256"], text_sha256(OLD_RS));
    assert_eq!(by_path("docs/notes.md")["base"], Value::Null);
    assert_eq!(by_path("gone.txt")["delete"], true);
    assert_eq!(by_path("gone.txt")["base"], gone_blob.as_str());
    assert_eq!(
        plan["leftOut"],
        json!([{ "path": "logo.bin", "reason": "binary" }])
    );
    check_walkthrough(&answer["result"]);
}

/// The walkthrough of [`the_agents_changes_become_a_plan`], or why there is
/// none (the indexer helper missing where the test runs).
fn check_walkthrough(result: &Value) {
    if let Some(why) = result.get("walkthroughError") {
        eprintln!("no walkthrough: {why}");
        assert_eq!(result["walkthrough"], Value::Null);
        return;
    }
    let flow = &result["walkthrough"];
    let ids: Vec<&str> = flow["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .filter_map(|n| n["id"].as_str())
        .collect();
    assert_eq!(ids[0], "summary", "{flow}");
    assert!(ids.contains(&"sym:src/lib.rs:answer:fn"), "{flow}");
    assert!(ids.contains(&"file:docs/notes.md"), "{flow}");
    let odd = flow["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|n| n["id"] == "file:docs/odd.md")
        .expect("odd.md");
    assert_eq!(odd["kind"], "risk", "{flow}");
    let in_macro = flow["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|n| n["id"] == "sym:macros/src/lib.rs:answer:fn")
        .expect("the macro's function");
    let body = in_macro["body"].as_str().expect("body");
    assert!(body.starts_with("Runs on your machine"), "{flow}");
}

#[test]
fn since_limits_the_review_to_later_work() {
    let fx = Fixture::new();
    let (id, worktree) = fx.new_worktree();
    write(&worktree, "src/lib.rs", NEW_RS.as_bytes());
    let first = fx.prepare(&id, None);
    if plan_or_skip(&first).is_none() {
        return;
    }
    let head = first["result"]["head"].as_str().expect("head").to_owned();
    write(&worktree, "docs/notes.md", ADDED_MD.as_bytes());
    let second = fx.prepare(&id, Some(&head));
    let plan = plan_or_skip(&second).expect("the same git as before");
    assert_eq!(second["result"]["base"], head.as_str());
    let paths: Vec<&str> = plan["changes"]
        .as_array()
        .expect("changes")
        .iter()
        .filter_map(|c| c["path"].as_str())
        .collect();
    assert_eq!(paths, ["docs/notes.md"]);
}

/// A chat opens without its agent, also when only the branch is left.
#[test]
fn the_work_of_a_worktree_that_is_gone_is_still_reviewed() {
    let fx = Fixture::new();
    let (id, worktree) = fx.new_worktree();
    write(&worktree, "src/lib.rs", NEW_RS.as_bytes());
    let first = fx.prepare(&id, None);
    if plan_or_skip(&first).is_none() {
        return;
    }
    fs::remove_dir_all(&worktree).expect("remove");
    let again = fx.prepare(&id, None);
    assert_eq!(again["result"]["head"], first["result"]["head"]);
    assert_eq!(again["result"]["plan"], first["result"]["plan"]);
}

/// What a Ruvi opened again does: it names no commit.
#[test]
fn without_since_the_review_starts_at_the_head_the_chat_kept() {
    let fx = Fixture::new();
    let (id, worktree) = fx.new_worktree();
    let chats = Chats::new(fx.data.path());
    let repo = fx.repo.canonicalize().expect("repo");
    let key = ChatKey::new(&repo, &id).expect("key");
    let chat = Chat {
        id: id.clone(),
        backend: "test".to_owned(),
        session_id: "s-1".to_owned(),
        title: None,
        last_used: 0,
        remade: false,
        reviewed: None,
        reviewed_test: false,
        model: None,
        unread: false,
        why_unread: WhyUnread::default(),
        memory: 0,
        works_for: WorksFor::default(),
        plan_task: None,
        talk: Talk::default(),
        opened: None,
    };
    let hold = chats.hold(&key).expect("hold");
    chats.store(&hold, &chat).expect("chat");
    write(&worktree, "src/lib.rs", NEW_RS.as_bytes());
    let first = fx.prepare(&id, None);
    if plan_or_skip(&first).is_none() {
        return;
    }
    let head = first["result"]["head"].clone();
    let params = json!({ "repoPath": fx.repo, "id": id, "head": head });
    let kept = fx.call("chat/reviewed", &params);
    assert_eq!(kept["result"], json!({}), "{kept}");
    write(&worktree, "docs/notes.md", ADDED_MD.as_bytes());
    let second = fx.prepare(&id, None);
    assert_eq!(second["result"]["base"], head, "{second}");
}

#[test]
fn a_since_that_is_not_an_object_id_is_refused() {
    let fx = Fixture::new();
    let (id, _) = fx.new_worktree();
    let answer = fx.prepare(&id, Some("HEAD~1"));
    assert_eq!(answer["error"]["code"], INVALID_PARAMS, "{answer}");
}
