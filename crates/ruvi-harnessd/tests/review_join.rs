//! `review/join` end to end: two agents and a user's unsaved edit in one file
//! all survive when joined through the confined `git merge-file` and
//! `ruvi-harness-indexer` helpers. Skipped without Ruvi's service, the indexer or the
//! minimum git version, except in CI, where they are required.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harnessd::supervisor::{GlobalQuotas, INVALID_PARAMS, REVIEW_ERROR, Supervisor};
use serde_json::{Value, json};

mod service;

const BASE_LIB: &str = "\
pub fn alpha() -> u32 {
    1
}

pub fn beta() -> u32 {
    2
}

pub fn gamma() -> u32 {
    3
}
";

const AGENT_A_LIB: &str = "\
pub fn alpha() -> u32 {
    10
}

pub fn beta() -> u32 {
    2
}

pub fn gamma() -> u32 {
    3
}
";

const AGENT_B_LIB: &str = "\
pub fn alpha() -> u32 {
    1
}

pub fn beta() -> u32 {
    2
}

pub fn gamma() -> u32 {
    30
}
";

const USER_UNSAVED_LIB: &str = "\
pub fn alpha() -> u32 {
    1
}

pub fn beta() -> u32 {
    20
}

pub fn gamma() -> u32 {
    3
}
";

const SHARED_BASE: &str = "\
pub fn shared(x: i32) -> i32 {
    let a = x + 1;
    let b = a + 2;
    let c = b + 3;
    let d = c + 4;
    let e = d + 5;
    e + 6
}
";

const SHARED_AGENT: &str = "\
pub fn shared(x: i32) -> i32 {
    let a = x + 10;
    let b = a + 2;
    let c = b + 3;
    let d = c + 4;
    let e = d + 5;
    e + 6
}
";

const SHARED_USER: &str = "\
pub fn shared(x: i32) -> i32 {
    let a = x + 1;
    let b = a + 2;
    let c = b + 3;
    let d = c + 4;
    let e = d + 5;
    e + 60
}
";

const CONFLICT_AGENT: &str = "\
pub fn alpha() -> u32 {
    100
}

pub fn beta() -> u32 {
    2
}

pub fn gamma() -> u32 {
    3
}
";

const CONFLICT_USER: &str = "\
pub fn alpha() -> u32 {
    200
}

pub fn beta() -> u32 {
    2
}

pub fn gamma() -> u32 {
    3
}
";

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

/// Skips a test that lacks `why`, except in CI.
fn skip(why: &Value) {
    assert!(std::env::var_os("CI").is_none(), "required in CI: {why}");
    eprintln!("skipping: {why}");
}

struct Fixture {
    _repo: tempfile::TempDir,
    _data: tempfile::TempDir,
    repo: PathBuf,
    supervisor: Supervisor,
}

impl Fixture {
    fn new(initial_lib: &str) -> Self {
        let repo_dir = tempfile::tempdir().expect("repo dir");
        let data_dir = tempfile::tempdir().expect("data dir");
        let repo = repo_dir.path().to_path_buf();
        git(&repo, &["init", "-q", "-b", "main"]);
        write(&repo, "src/lib.rs", initial_lib.as_bytes());
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "--no-verify", "-m", "base"]);
        let supervisor = Supervisor::new(data_dir.path(), GlobalQuotas::default())
            .with_own_program(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")));
        Self {
            _repo: repo_dir,
            _data: data_dir,
            repo,
            supervisor,
        }
    }

    fn call(&self, method: &str, params: &Value) -> Value {
        let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        self.supervisor.handle_request(&request).expect("an answer")
    }

    fn new_worktree(&self, agent: &str) -> (String, PathBuf) {
        let answer = self.call(
            "worktree/new",
            &json!({ "repoPath": self.repo, "agent": agent }),
        );
        let worktree = &answer["result"]["worktree"];
        let id = worktree["id"].as_str().expect("id").to_owned();
        let path = PathBuf::from(worktree["path"].as_str().expect("path"));
        (id, path)
    }

    fn prepare(&self, id: &str) -> Option<(String, String)> {
        let answer = self.call(
            "review/prepare",
            &json!({ "repoPath": self.repo, "id": id }),
        );
        if let Some(error) = answer.get("error") {
            assert_eq!(error["code"], REVIEW_ERROR, "{answer}");
            skip(&error["message"]);
            return None;
        }
        let base = answer["result"]["base"].as_str().expect("base").to_owned();
        let head = answer["result"]["head"].as_str().expect("head").to_owned();
        Some((base, head))
    }

    fn join(&self, id: &str, base: &str, head: &str, files: &Value) -> Value {
        self.call(
            "review/join",
            &json!({
                "repoPath": self.repo,
                "id": id,
                "base": base,
                "head": head,
                "files": files,
            }),
        )
    }
}

/// Returns `results` from a `review/join` response, or `None` when sandbox
/// prerequisites (Ruvi's service, indexer helper, git floor) are missing.
fn results_or_skip(answer: &Value) -> Option<&[Value]> {
    if !service::is_there("review_join") {
        return None;
    }
    if let Some(error) = answer.get("error") {
        let message = error["message"].as_str().unwrap_or_default();
        assert_eq!(error["code"], REVIEW_ERROR, "{answer}");
        if message.contains("indexer") || message.contains("version floor") {
            skip(&error["message"]);
            return None;
        }
        panic!("unexpected review/join error: {answer}");
    }
    Some(
        answer["result"]["results"]
            .as_array()
            .expect("results")
            .as_slice(),
    )
}

#[test]
fn two_agents_and_unsaved_edit_all_survive() {
    let fx = Fixture::new(BASE_LIB);
    let (id_a, wt_a) = fx.new_worktree("agent-a");
    let (id_b, wt_b) = fx.new_worktree("agent-b");
    write(&wt_a, "src/lib.rs", AGENT_A_LIB.as_bytes());
    write(&wt_b, "src/lib.rs", AGENT_B_LIB.as_bytes());
    let Some((base_a, head_a)) = fx.prepare(&id_a) else {
        return;
    };
    let Some((base_b, head_b)) = fx.prepare(&id_b) else {
        return;
    };
    let join_a = fx.join(
        &id_a,
        &base_a,
        &head_a,
        &json!([{ "path": "src/lib.rs", "current": USER_UNSAVED_LIB }]),
    );
    let Some(res_a) = results_or_skip(&join_a) else {
        return;
    };
    assert_eq!(res_a.len(), 1);
    assert_eq!(res_a[0]["outcome"], "joined", "{join_a}");
    assert_eq!(res_a[0]["bothSides"], json!([]));
    let text_a = res_a[0]["text"].as_str().expect("joined text");
    assert!(text_a.contains("10"), "{text_a}");
    assert!(text_a.contains("20"), "{text_a}");
    assert!(text_a.contains("3\n"), "{text_a}");

    let join_b = fx.join(
        &id_b,
        &base_b,
        &head_b,
        &json!([{ "path": "src/lib.rs", "current": text_a }]),
    );
    let Some(res_b) = results_or_skip(&join_b) else {
        return;
    };
    assert_eq!(res_b.len(), 1);
    assert_eq!(res_b[0]["outcome"], "joined", "{join_b}");
    assert_eq!(res_b[0]["bothSides"], json!([]));
    let text_ab = res_b[0]["text"].as_str().expect("joined text");
    assert!(text_ab.contains("10"), "{text_ab}");
    assert!(text_ab.contains("20"), "{text_ab}");
    assert!(text_ab.contains("30"), "{text_ab}");
}

#[test]
fn work_after_a_rejected_change_is_joined_without_it() {
    let fx = Fixture::new(BASE_LIB);
    let (id, worktree) = fx.new_worktree("agent-a");
    write(&worktree, "src/lib.rs", AGENT_A_LIB.as_bytes());
    let Some((_, rejected)) = fx.prepare(&id) else {
        return;
    };
    // The agent keeps its rejected change to `alpha`, and changes `gamma`.
    let later = AGENT_A_LIB.replace("    3\n", "    30\n");
    write(&worktree, "src/lib.rs", later.as_bytes());
    let Some((_, head)) = fx.prepare(&id) else {
        return;
    };
    let answer = fx.join(
        &id,
        &rejected,
        &head,
        &json!([{ "path": "src/lib.rs", "current": BASE_LIB }]),
    );
    let Some(results) = results_or_skip(&answer) else {
        return;
    };
    assert_eq!(results[0]["outcome"], "joined", "{answer}");
    assert_eq!(results[0]["text"], AGENT_B_LIB);
}

#[test]
fn a_rejected_change_done_again_is_joined() {
    let fx = Fixture::new(BASE_LIB);
    let (id, worktree) = fx.new_worktree("agent-a");
    write(&worktree, "src/lib.rs", AGENT_A_LIB.as_bytes());
    write(&worktree, "src/new.rs", b"pub fn one() {}\n");
    let Some((_, first)) = fx.prepare(&id) else {
        return;
    };
    write(&worktree, "src/lib.rs", CONFLICT_AGENT.as_bytes());
    write(&worktree, "src/new.rs", b"pub fn two() {}\n");
    let (_, second) = fx.prepare(&id).expect("the same git");
    // The user has neither the first version nor this one.
    let last = CONFLICT_AGENT.replace("100", "1000");
    write(&worktree, "src/lib.rs", last.as_bytes());
    write(&worktree, "src/new.rs", b"pub fn three() {}\n");
    let (_, head) = fx.prepare(&id).expect("the same git");
    for rejected in [first, second] {
        let answer = fx.join(
            &id,
            &rejected,
            &head,
            &json!([
                { "path": "src/lib.rs", "current": BASE_LIB },
                { "path": "src/new.rs", "current": null },
            ]),
        );
        let Some(results) = results_or_skip(&answer) else {
            return;
        };
        assert_eq!(results[0]["outcome"], "joined", "{answer}");
        assert_eq!(results[0]["text"], last);
        assert_eq!(results[1]["outcome"], "joined", "{answer}");
        assert_eq!(results[1]["text"], "pub fn three() {}\n");
    }
}

#[test]
fn a_rejected_change_done_again_keeps_what_the_user_accepted_and_wrote() {
    let fx = Fixture::new(BASE_LIB);
    let (id, worktree) = fx.new_worktree("agent-a");
    let both = AGENT_A_LIB.replace("    3\n", "    30\n");
    write(&worktree, "src/lib.rs", both.as_bytes());
    let Some((_, reviewed)) = fx.prepare(&id) else {
        return;
    };
    // The user took `gamma`, not `alpha`, and wrote `beta`.
    let user = AGENT_B_LIB.replace("    2\n", "    20\n");
    let again = both.replace("    10\n", "    11\n");
    write(&worktree, "src/lib.rs", again.as_bytes());
    let (_, head) = fx.prepare(&id).expect("the same git");
    let answer = fx.join(
        &id,
        &reviewed,
        &head,
        &json!([{ "path": "src/lib.rs", "current": user }]),
    );
    let Some(results) = results_or_skip(&answer) else {
        return;
    };
    assert_eq!(results[0]["outcome"], "joined", "{answer}");
    assert_eq!(results[0]["text"], again.replace("    2\n", "    20\n"));
}

#[test]
fn same_function_edited_on_both_sides_is_joined_and_marked() {
    let fx = Fixture::new(SHARED_BASE);
    let (id_a, wt_a) = fx.new_worktree("agent-a");
    write(&wt_a, "src/lib.rs", SHARED_AGENT.as_bytes());
    let Some((base, head)) = fx.prepare(&id_a) else {
        return;
    };
    let answer = fx.join(
        &id_a,
        &base,
        &head,
        &json!([{ "path": "src/lib.rs", "current": SHARED_USER }]),
    );
    let Some(results) = results_or_skip(&answer) else {
        return;
    };
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["outcome"], "joined", "{answer}");
    let text = results[0]["text"].as_str().expect("joined text");
    assert!(text.contains("x + 10"), "{text}");
    assert!(text.contains("e + 60"), "{text}");
    assert_eq!(
        results[0]["bothSides"],
        json!([{ "qualname": "shared", "kind": "fn" }])
    );
}

#[test]
fn overlapping_conflict_is_held() {
    let fx = Fixture::new(BASE_LIB);
    let (id_a, wt_a) = fx.new_worktree("agent-a");
    write(&wt_a, "src/lib.rs", CONFLICT_AGENT.as_bytes());
    let Some((base, head)) = fx.prepare(&id_a) else {
        return;
    };
    let answer = fx.join(
        &id_a,
        &base,
        &head,
        &json!([{ "path": "src/lib.rs", "current": CONFLICT_USER }]),
    );
    let Some(results) = results_or_skip(&answer) else {
        return;
    };
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["outcome"], "held", "{answer}");
    assert_eq!(results[0]["reason"], "line_conflict");
}

#[test]
fn path_outside_diff_is_rejected() {
    let fx = Fixture::new(BASE_LIB);
    let (id_a, wt_a) = fx.new_worktree("agent-a");
    write(&wt_a, "src/lib.rs", AGENT_A_LIB.as_bytes());
    let Some((base, head)) = fx.prepare(&id_a) else {
        return;
    };
    let answer = fx.join(
        &id_a,
        &base,
        &head,
        &json!([{ "path": "Cargo.toml", "current": "x" }]),
    );
    let Some(error) = answer.get("error") else {
        panic!("expected error for path outside diff, got {answer}");
    };
    assert_eq!(error["code"], INVALID_PARAMS, "{answer}");
    assert!(
        error["message"]
            .as_str()
            .unwrap_or_default()
            .contains("Cargo.toml"),
        "{answer}"
    );
}
