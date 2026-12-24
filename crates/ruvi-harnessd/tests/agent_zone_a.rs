//! `agent/*` end to end: the daemon starts a fake driver (this test binary) in
//! a real Zone A (`bwrap` + Landlock), prompts it, forwards its tool asks to
//! the client, cancels a turn and stops it. `harness = false`, because the driver speaks JSON-RPC on stdout.

use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use ruvi_harness_sandbox::MCP_SOCKET_NAME;
use ruvi_harnessd::agent_shell::{DENY_PLAN, DENY_USER};
use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::config::HarnessConfig;
use ruvi_harnessd::connection::serve_connection;
use ruvi_harnessd::peer::{AGENT_CONFIRM, AGENT_OUTPUT, PeerAsk};
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

#[path = "agent_zone_a/explain.rs"]
mod explain;
#[path = "agent_zone_a/fake_driver.rs"]
mod fake_driver;
#[path = "agent_zone_a/spend.rs"]
mod spend;
#[path = "agent_zone_a/turn_mode.rs"]
mod turn_mode;
use fake_driver::run_fake_driver;

/// Environment variable that turns this binary into the fake driver.
const ROLE_ENV: &str = "RUVI_AGENT_TEST_ROLE";
const DRIVER_ROLE: &str = "zone_driver";
/// Prompt that makes the fake driver wait for `driver/cancel`.
const WAIT_PROMPT: &str = "wait for cancel";
/// Prompt that makes the fake driver emit several kinds of output.
const STREAM_PROMPT: &str = "stream a reply";
/// Prompt that makes the fake driver emit more output than one turn streams.
const FLOOD_PROMPT: &str = "flood the client";
/// Deltas the flood prompt emits, each of [`FLOOD_DELTA_BYTES`].
const FLOOD_DELTAS: usize = 64;
const FLOOD_DELTA_BYTES: usize = 64 * 1024;
/// Prompt that ends the turn without reporting anything.
const SILENT_PROMPT: &str = "say nothing";
/// Prompt that reports usage and then fails the turn.
const FAIL_PROMPT: &str = "spend and fail";
/// How the daemon's explanation prompt starts.
const EXPLAIN_PROMPT_START: &str = "You are explaining one change";
/// What the fake driver answers to it, after `mode=<mode>`.
const EXPLAIN_ANSWER: &str = "It now returns 43.";
/// Prompt that makes the fake driver ask to run a tool.
const ASK_PROMPT: &str = "ask to run a tool";
/// Prompt that makes the fake driver call the `shell` tool, on the socket and
/// without asking first, and report what came back.
const SHELL_PROMPT: &str = "run a shell command";
/// The command line it runs: it writes a file in the worktree.
const SHELL_COMMAND: &str = "echo written > from-shell.txt; cat from-shell.txt";
/// Home file target and contents checked inside the zone.
const LOGIN_TARGET: &str = ".fake/login.json";
const LOGIN_TEXT: &str = "{\"token\":\"user-owned\"}";
/// Time the cancel test waits before cancelling.
const CANCEL_DELAY: Duration = Duration::from_millis(300);
/// Longest the turn after an abandoned one may take.
const STALL_LIMIT: Duration = Duration::from_secs(30);
const BACKEND: &str = "fake";
/// Usage the fake driver reports for an ordinary prompt.
const INPUT_TOKENS: u64 = 3;
const OUTPUT_TOKENS: u64 = 4;
const COST_MICROS: u64 = 5;
const USAGE_TOKENS: u64 = INPUT_TOKENS + OUTPUT_TOKENS;
/// Names a host directory the agent must not see (the main checkout).
const PRIVATE_ENV: &str = "RUVI_AGENT_TEST_PRIVATE";
/// Names git's helper directory, which Zone A must hide.
const GIT_HELPERS_ENV: &str = "RUVI_AGENT_TEST_GIT_HELPERS";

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
    tool_asks_reach_the_client(&fx);
    shell_commands_wait_for_the_client(&fx);
    output_streams_before_the_response(&fx);
    a_closed_client_does_not_stall_the_agent(&fx);
    spend::a_tripped_spend_cap_refuses_the_next_prompt(&fx);
    spend::each_agent_has_its_own_cap(&fx);
    spend::a_failed_turn_still_counts(&fx);
    spend::a_capped_agent_that_reports_nothing_is_refused(&fx);
    explain::explanations_wait_for_the_turn_and_are_cached(&fx);
    turn_mode::a_queued_prompt_does_not_change_the_running_turns_mode(&fx);
    println!("agent_zone_a: all 13 checks passed");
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
        self.supervisor_with(command, &json!({}), &json!({}))
    }

    /// Like [`Self::supervisor`], with extra top-level keys and extra keys in
    /// the agent's table.
    fn supervisor_with(&self, command: &Path, top: &Value, agent: &Value) -> Supervisor {
        let helpers = ruvi_harnessd::shim::git_helper_dir(std::env::var_os("PATH").as_deref())
            .unwrap()
            .unwrap_or_default();
        let mut entry = json!({
            "kind": "driver",
            "command": [command],
            "env": { ROLE_ENV: DRIVER_ROLE, PRIVATE_ENV: self.repo, GIT_HELPERS_ENV: helpers },
            "home_files": [{ "source": self.login, "target": LOGIN_TARGET }],
        });
        extend(&mut entry, agent);
        let mut table = json!({ "agents": { BACKEND: entry } });
        extend(&mut table, top);
        let (config, problem) = HarnessConfig::from_value(&table);
        assert_eq!(problem, None);
        Supervisor::with_config(&self.data, config)
            .with_trampoline(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")))
    }

    fn worktree_count(&self, sup: &Supervisor) -> usize {
        let res = call(sup, "worktree/list", &json!({ "repoPath": self.repo })).unwrap();
        res["worktrees"].as_array().unwrap().len()
    }
}

/// Adds the keys of `extra` to `object`.
fn extend(object: &mut Value, extra: &Value) {
    object
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
}

fn call(sup: &Supervisor, method: &str, params: &Value) -> Result<Value, String> {
    let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let resp = sup.handle_request(&msg).unwrap();
    match resp.get("error") {
        Some(err) => Err(err["message"].as_str().unwrap_or_default().to_owned()),
        None => Ok(resp["result"].clone()),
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
    let err = call(
        &sup,
        "agent/start",
        &json!({ "repoPath": fx.repo, "backend": "nope" }),
    )
    .unwrap_err();
    assert!(err.contains("no agent `nope`"), "{err}");
    println!("test unknown_backend_is_an_error ... ok");
}

fn failed_start_leaves_nothing_behind(fx: &Fixture) {
    let sup = fx.supervisor(Path::new("/nonexistent/driver"));
    let before = fx.worktree_count(&sup);
    let err = call(
        &sup,
        "agent/start",
        &json!({ "repoPath": fx.repo, "backend": BACKEND }),
    )
    .unwrap_err();
    assert_ne!(err, String::new(), "a failed start explains why");
    assert_eq!(fx.worktree_count(&sup), before, "worktree removed");
    let status = call(&sup, "daemon/status", &Value::Null).unwrap();
    assert_eq!(
        status["quotaSnapshot"]["usage"]["active_agents"], 0,
        "{status}"
    );
    println!("test failed_start_leaves_nothing_behind ... ok");
}

fn start_prompt_cancel_and_stop(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let started = call(
        &sup,
        "agent/start",
        &json!({ "repoPath": fx.repo, "backend": BACKEND }),
    )
    .unwrap();
    let id = started["agent"]["id"].as_str().unwrap().to_owned();
    let worktree = PathBuf::from(started["agent"]["worktree"].as_str().unwrap());
    let log = PathBuf::from(started["agent"]["log"].as_str().unwrap());

    let turn = call(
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
    let tools = ruvi_harnessd::agent_mcp_service::AGENT_TOOLS.len();
    assert!(
        text.contains(&format!("mcp_tools={tools}")),
        "the agent reaches its MCP socket through the daemon-named bridge: {text}"
    );
    // `git` in Zone A is the shim: it runs in Zone C through shell_git with
    // its real status, refusals exit with the denied status, and git's
    // helper copy is not there to run instead.
    assert!(text.contains("git=true:0"), "{text}");
    let denied = ruvi_harnessd::shim::EXIT_DENIED;
    assert!(text.contains(&format!("git_push=:{denied}")), "{text}");
    assert!(text.contains("git_helper=hidden"), "{text}");
    // `cargo` and `rustc` on CI are rustup's copies in ~/.cargo/bin, which
    // the shim covers: the refused install never reaches the network, and
    // no real toolchain binary runs in Zone A.
    assert!(text.contains(&format!("cargo_install={denied}")), "{text}");
    assert!(text.contains(&format!("rustc={denied}")), "{text}");
    let mcp_socket = log.with_file_name("mcp").join(MCP_SOCKET_NAME);
    assert!(mcp_socket.exists(), "MCP socket on the host while running");
    assert_eq!(turn["proxyKilled"], false);
    // The flight recorder kept the turn the driver reported.
    let stats = collective::stats::log::replay(&fx.data, &id).unwrap();
    assert_eq!(
        (stats.stats.input(), stats.stats.output()),
        (INPUT_TOKENS, OUTPUT_TOKENS)
    );
    // The refused `git push` and `cargo install` the fake driver ran.
    assert_eq!(stats.stats.wasted_calls(), 2);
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
    call(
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

    let list = call(&sup, "agent/list", &Value::Null).unwrap();
    assert_eq!(list["agents"].as_array().unwrap().len(), 1);
    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    let list = call(&sup, "agent/list", &Value::Null).unwrap();
    assert_eq!(list["agents"], json!([]));
    assert!(!log.exists(), "agent dir removed on stop");
    assert!(!mcp_socket.exists(), "MCP socket removed on stop");
    assert!(worktree.exists(), "the worktree stays for review");
    println!("test start_prompt_cancel_and_stop ... ok");
}

/// The client end of a connection: answers every ask with `allow`.
struct FakeClient {
    allow: bool,
    asked: Vec<Value>,
}

impl PeerAsk for FakeClient {
    fn ask(&mut self, method: &str, params: &Value, _timeout: Duration) -> Option<Value> {
        assert_eq!(method, AGENT_CONFIRM);
        self.asked.push(params.clone());
        Some(json!({ "allow": self.allow }))
    }

    fn notify(&mut self, _method: &str, _params: &Value) {}
}

/// Prompts with [`ASK_PROMPT`]; returns the agent's reply and what was asked.
fn ask_turn(sup: &Supervisor, fx: &Fixture, id: &str, extra: &Value) -> (String, Vec<Value>) {
    client_turn(sup, fx, id, ASK_PROMPT, true, extra)
}

/// Prompts with `prompt` and a client that gives `allow` to every ask;
/// returns the agent's reply and what was asked.
fn client_turn(
    sup: &Supervisor,
    fx: &Fixture,
    id: &str,
    prompt: &str,
    allow: bool,
    extra: &Value,
) -> (String, Vec<Value>) {
    let mut params = json!({ "repoPath": fx.repo, "id": id, "prompt": prompt });
    params
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let mut client = FakeClient {
        allow,
        asked: Vec::new(),
    };
    let msg = json!({ "jsonrpc": "2.0", "id": 3, "method": "agent/prompt", "params": params });
    let resp = sup.handle_request_with(&msg, Some(&mut client)).unwrap();
    let text = resp["result"]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    (text, client.asked)
}

/// `shell` asks by itself, whether or not the driver asked: a no, Plan mode
/// or a client that takes no questions leaves the command unrun, and a yes
/// runs it in the agent's worktree.
fn shell_commands_wait_for_the_client(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let started = call(
        &sup,
        "agent/start",
        &json!({ "repoPath": fx.repo, "backend": BACKEND }),
    )
    .unwrap();
    let id = started["agent"]["id"].as_str().unwrap().to_owned();
    let written =
        PathBuf::from(started["agent"]["worktree"].as_str().unwrap()).join("from-shell.txt");
    let turn = |allow, extra: Value| client_turn(&sup, fx, &id, SHELL_PROMPT, allow, &extra);

    let refusals = [
        (false, json!({ "confirm": true }), DENY_USER, 1),
        (true, json!({}), DENY_USER, 0),
        (
            true,
            json!({ "confirm": true, "mode": "plan" }),
            DENY_PLAN,
            0,
        ),
    ];
    for (allow, extra, line, asks) in refusals {
        let (text, asked) = turn(allow, extra);
        assert_eq!(text, line);
        assert_eq!(asked.len(), asks);
        assert!(!written.exists(), "{line}");
    }

    let (text, asked) = turn(true, json!({ "confirm": true }));
    assert!(
        text.starts_with("written\nshell exited with status 0"),
        "{text}"
    );
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["tool"], "shell");
    assert_eq!(
        asked[0]["input"],
        json!({ "command": SHELL_COMMAND }).to_string()
    );
    assert!(written.exists());

    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    println!("test shell_commands_wait_for_the_client ... ok");
}

fn tool_asks_reach_the_client(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let started = call(
        &sup,
        "agent/start",
        &json!({ "repoPath": fx.repo, "backend": BACKEND }),
    )
    .unwrap();
    let id = started["agent"]["id"].as_str().unwrap().to_owned();

    let (text, asked) = ask_turn(&sup, fx, &id, &json!({ "confirm": true }));
    assert_eq!(text, "decision=allow");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["id"], id.as_str());
    assert_eq!(asked[0]["backend"], BACKEND);
    assert_eq!(asked[0]["tool"], "Bash");
    assert_eq!(asked[0]["summary"], "Run: ls");
    assert_eq!(asked[0]["input"], "{\"command\":\"ls\"}");

    let (text, asked) = ask_turn(&sup, fx, &id, &json!({}));
    assert_eq!(text, "decision=deny", "no confirm flag, no ask");
    assert_eq!(asked.len(), 0);

    let (text, asked) = ask_turn(&sup, fx, &id, &json!({ "confirm": true, "mode": "plan" }));
    assert_eq!(text, "decision=deny", "plan mode runs no tools");
    assert_eq!(asked.len(), 0);

    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    println!("test tool_asks_reach_the_client ... ok");
}

/// Starts an agent and returns its id.
fn start_agent(sup: &Supervisor, fx: &Fixture) -> String {
    let started = call(
        sup,
        "agent/start",
        &json!({ "repoPath": fx.repo, "backend": BACKEND }),
    )
    .unwrap();
    started["agent"]["id"].as_str().unwrap().to_owned()
}

/// Serves `count` connections of `sup` on a fresh socket.
fn serve(sup: &Supervisor, count: usize) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("d.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let sup = sup.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(count) {
            serve_connection(&sup, stream.unwrap());
        }
    });
    (dir, path)
}

fn output_streams_before_the_response(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let id = start_agent(&sup, fx);
    let (_dir, socket) = serve(&sup, 2);
    let client = DaemonClient::new(socket);
    let params = json!({ "repoPath": fx.repo, "id": id, "prompt": STREAM_PROMPT });

    for turn in 1..=2 {
        let mut seen = Vec::new();
        let result = client
            .call_streaming(
                "agent/prompt",
                &params,
                &mut |method, _| Err((-32601, method.to_owned())),
                &mut |method, note| {
                    assert_eq!(method, AGENT_OUTPUT);
                    seen.push(note.clone());
                },
            )
            .unwrap();
        let chunk =
            |kind: &str, text: &str| json!({ "id": id, "turn": turn, "kind": kind, "text": text });
        assert_eq!(
            seen,
            vec![
                chunk("text", "one "),
                chunk("tool", "Bash: Run: ls"),
                chunk("text", "two"),
                chunk("status", "slow down"),
            ]
        );
        assert_eq!(result["text"], "one two", "the response is unchanged");
    }
    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    println!("test output_streams_before_the_response ... ok");
}

fn a_closed_client_does_not_stall_the_agent(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let id = start_agent(&sup, fx);
    let (_dir, socket) = serve(&sup, 1);
    let mut gone = UnixStream::connect(socket).unwrap();
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "agent/prompt",
        "params": { "repoPath": fx.repo, "id": id, "prompt": FLOOD_PROMPT } });
    writeln!(gone, "{request}").unwrap();
    drop(gone);

    // The next turn needs the backend, which the abandoned turn holds until
    // it ends.
    let (done, next_turn) = std::sync::mpsc::channel();
    let (next_sup, repo, next_id) = (sup.clone(), fx.repo.clone(), id.clone());
    std::thread::spawn(move || {
        std::thread::sleep(CANCEL_DELAY);
        let params = json!({ "repoPath": repo, "id": next_id, "prompt": STREAM_PROMPT });
        done.send(call(&next_sup, "agent/prompt", &params)).unwrap();
    });
    let turn = next_turn.recv_timeout(STALL_LIMIT).expect("agent stalled");
    assert_eq!(turn.unwrap()["text"], "one two");
    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    println!("test a_closed_client_does_not_stall_the_agent ... ok");
}
