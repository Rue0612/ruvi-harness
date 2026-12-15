//! `agent/*` end to end: the daemon starts a fake driver (this test binary) in
//! a real Zone A (`bwrap` + Landlock), prompts it, cancels a turn and stops
//! it. `harness = false`, because the driver speaks JSON-RPC on stdout.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use ruvi_harnessd::config::HarnessConfig;
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

/// Environment variable that turns this binary into the fake driver.
const ROLE_ENV: &str = "RUVI_AGENT_TEST_ROLE";
const DRIVER_ROLE: &str = "zone_driver";
/// Prompt that makes the fake driver wait for `driver/cancel`.
const WAIT_PROMPT: &str = "wait for cancel";
/// Home file target and contents checked inside the zone.
const LOGIN_TARGET: &str = ".fake/login.json";
const LOGIN_TEXT: &str = "{\"token\":\"user-owned\"}";
/// Time the cancel test waits before cancelling.
const CANCEL_DELAY: Duration = Duration::from_millis(300);
const BACKEND: &str = "fake";
/// Names a host directory the agent must not see (the main checkout).
const PRIVATE_ENV: &str = "RUVI_AGENT_TEST_PRIVATE";

fn main() {
    if std::env::var(ROLE_ENV).as_deref() == Ok(DRIVER_ROLE) {
        run_fake_driver();
        return;
    }
    let in_ci = std::env::var_os("GITHUB_ACTIONS").is_some();
    if !cfg!(target_os = "linux") {
        println!("skipped agent_zone_a: Zone A needs Linux");
        return;
    }
    if !bwrap_works() {
        assert!(!in_ci, "bwrap must work in CI");
        println!("skipped agent_zone_a: bwrap is missing or not permitted");
        return;
    }
    let fx = Fixture::new();
    unknown_backend_is_an_error(&fx);
    failed_start_leaves_nothing_behind(&fx);
    start_prompt_cancel_and_stop(&fx);
    println!("agent_zone_a: all 3 checks passed");
}

fn bwrap_works() -> bool {
    Command::new("bwrap")
        .args(["--unshare-all", "--ro-bind", "/", "/", "true"])
        .status()
        .is_ok_and(|s| s.success())
}

struct Fixture {
    _tmp: tempfile::TempDir,
    repo: PathBuf,
    data: PathBuf,
    login: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "hi\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        let login = tmp.path().join("login.json");
        std::fs::write(&login, LOGIN_TEXT).unwrap();
        Self {
            _tmp: tmp,
            repo,
            data,
            login,
        }
    }

    fn supervisor(&self, command: &Path) -> Supervisor {
        let (config, problem) = HarnessConfig::from_value(&json!({
            "backends": { BACKEND: {
                "kind": "driver",
                "command": [command],
                "env": { ROLE_ENV: DRIVER_ROLE, PRIVATE_ENV: self.repo },
                "home_files": [{ "source": self.login, "target": LOGIN_TARGET }],
            }},
        }));
        assert_eq!(problem, None);
        Supervisor::with_config(&self.data, config)
            .with_trampoline(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")))
    }

    fn call(&self, sup: &Supervisor, method: &str, params: &Value) -> Result<Value, String> {
        let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let resp = sup.handle_request(&msg).unwrap();
        match resp.get("error") {
            Some(err) => Err(err["message"].as_str().unwrap_or_default().to_owned()),
            None => Ok(resp["result"].clone()),
        }
    }

    fn worktree_count(&self, sup: &Supervisor) -> usize {
        let res = self
            .call(sup, "worktree/list", &json!({ "repoPath": self.repo }))
            .unwrap();
        res["worktrees"].as_array().unwrap().len()
    }
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

fn unknown_backend_is_an_error(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let err = fx
        .call(
            &sup,
            "agent/start",
            &json!({ "repoPath": fx.repo, "backend": "nope" }),
        )
        .unwrap_err();
    assert!(err.contains("no backend `nope`"), "{err}");
    println!("test unknown_backend_is_an_error ... ok");
}

fn failed_start_leaves_nothing_behind(fx: &Fixture) {
    let sup = fx.supervisor(Path::new("/nonexistent/driver"));
    let before = fx.worktree_count(&sup);
    let err = fx
        .call(
            &sup,
            "agent/start",
            &json!({ "repoPath": fx.repo, "backend": BACKEND }),
        )
        .unwrap_err();
    assert!(!err.is_empty());
    assert_eq!(fx.worktree_count(&sup), before, "worktree removed");
    let status = fx.call(&sup, "daemon/status", &Value::Null).unwrap();
    assert_eq!(
        status["quotaSnapshot"]["usage"]["active_agents"], 0,
        "{status}"
    );
    println!("test failed_start_leaves_nothing_behind ... ok");
}

fn start_prompt_cancel_and_stop(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let started = fx
        .call(
            &sup,
            "agent/start",
            &json!({ "repoPath": fx.repo, "backend": BACKEND }),
        )
        .unwrap();
    let id = started["agent"]["id"].as_str().unwrap().to_owned();
    let worktree = PathBuf::from(started["agent"]["worktree"].as_str().unwrap());
    let log = PathBuf::from(started["agent"]["log"].as_str().unwrap());

    let turn = fx
        .call(
            &sup,
            "agent/prompt",
            &json!({ "repoPath": fx.repo, "id": id, "prompt": "check" }),
        )
        .unwrap();
    let text = turn["text"].as_str().unwrap();
    let canonical = worktree.canonicalize().unwrap();
    assert!(
        text.contains(&format!("cwd={}", canonical.display())),
        "{text}"
    );
    assert!(text.contains("login=ok"), "{text}");
    assert!(text.contains("login_write=denied"), "{text}");
    assert!(text.contains("proxy=http://127.0.0.1:"), "{text}");
    assert!(text.contains("host_file=denied"), "{text}");
    assert_eq!(turn["proxyKilled"], false);
    let logged = std::fs::read_to_string(&log).unwrap();
    assert!(
        logged.contains("landlock abi"),
        "ran in the sandbox: {logged}"
    );
    assert!(logged.contains("proxy relay 127.0.0.1:"), "{logged}");

    let prompting = {
        let (sup, repo, id) = (sup.clone(), fx.repo.clone(), id.clone());
        std::thread::spawn(move || {
            let msg = json!({ "jsonrpc": "2.0", "id": 2, "method": "agent/prompt",
                "params": { "repoPath": repo, "id": id, "prompt": WAIT_PROMPT } });
            sup.handle_request(&msg).unwrap()
        })
    };
    std::thread::sleep(CANCEL_DELAY);
    fx.call(
        &sup,
        "agent/cancel",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    let cancelled = prompting.join().unwrap();
    assert_eq!(
        cancelled["result"]["report"]["stop_reason"], "cancelled",
        "{cancelled}"
    );

    let list = fx.call(&sup, "agent/list", &Value::Null).unwrap();
    assert_eq!(list["agents"].as_array().unwrap().len(), 1);
    fx.call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    let list = fx.call(&sup, "agent/list", &Value::Null).unwrap();
    assert!(list["agents"].as_array().unwrap().is_empty());
    assert!(!log.exists(), "agent dir removed on stop");
    assert!(worktree.exists(), "the worktree stays for review");
    println!("test start_prompt_cancel_and_stop ... ok");
}

/// The fake driver: speaks driver protocol v1 and reports what it sees.
fn run_fake_driver() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    let mut waiting: Option<Value> = None;
    for line in stdin.lock().lines().map_while(Result::ok) {
        let msg: Value = serde_json::from_str(&line).unwrap();
        let id = msg.get("id").cloned();
        let reply = |out: &mut std::io::Stdout, id: &Value, result: Value| {
            let resp = json!({ "jsonrpc": "2.0", "id": id, "result": result });
            writeln!(out, "{resp}").unwrap();
            out.flush().unwrap();
        };
        match msg["method"].as_str().unwrap_or_default() {
            "driver/initialize" => reply(&mut out, &id.unwrap(), json!({ "protocolVersion": 1 })),
            "driver/session_open" => {
                reply(&mut out, &id.unwrap(), json!({ "sessionId": "s-1" }));
            }
            "driver/prompt" if msg["params"]["prompt"] == WAIT_PROMPT => waiting = id,
            "driver/prompt" => {
                emit(
                    &mut out,
                    &json!({ "type": "text_delta", "text": observations() }),
                );
                emit(
                    &mut out,
                    &json!({ "type": "usage", "input_tokens": 3, "output_tokens": 4, "cost_micros": 5 }),
                );
                reply(&mut out, &id.unwrap(), json!({ "stopReason": "end_turn" }));
            }
            "driver/cancel" => {
                if let Some(id) = waiting.take() {
                    reply(&mut out, &id, json!({ "stopReason": "cancelled" }));
                }
            }
            _ => {}
        }
    }
}

fn emit(out: &mut std::io::Stdout, event: &Value) {
    let note = json!({ "jsonrpc": "2.0", "method": "driver/event", "params": event });
    writeln!(out, "{note}").unwrap();
    out.flush().unwrap();
}

fn observations() -> String {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let login_path = home.join(LOGIN_TARGET);
    let login = std::fs::read_to_string(&login_path).ok();
    let login_write = std::fs::OpenOptions::new().append(true).open(&login_path);
    let host_file = std::fs::read_dir(std::env::var_os(PRIVATE_ENV).unwrap_or_default());
    format!(
        "cwd={} login={} login_write={} proxy={} host_file={}",
        std::env::current_dir().unwrap_or_default().display(),
        if login.as_deref() == Some(LOGIN_TEXT) {
            "ok"
        } else {
            "missing"
        },
        if login_write.is_err() {
            "denied"
        } else {
            "allowed"
        },
        std::env::var("HTTP_PROXY").unwrap_or_default(),
        if host_file.is_err() {
            "denied"
        } else {
            "readable"
        },
    )
}
