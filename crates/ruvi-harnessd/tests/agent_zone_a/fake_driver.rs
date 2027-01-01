//! The fake driver `agent_zone_a` starts in Zone A: speaks driver protocol v1
//! on stdio and reports what it sees.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use ruvi_harness_sandbox::{MCP_SOCKET_NAME, ZONE_A_MCP_DIR};
use ruvi_harnessd::agent_chat_read::TOOL_CHAT_READ;
use ruvi_harnessd::agent_help::TOOL_RUVI_HELP;
use ruvi_harnessd::agent_shell_cargo::TOOL_SHELL_CARGO;
use serde_json::{Value, json};

use std::path::Path;

use ruvi_harnessd::backend::driver::NOT_SIGNED_IN;

use super::accepted::{is_accepted_prompt, read_code};
use super::access;
use super::chat::CHAT_PROMPT;
use super::contracts::{is_shared_prompt, work_on_shared};
use super::draft::{self, PROPOSE_PROMPT, propose};
use super::explain::EXPLAIN_ANSWER;
use super::fixed_files::{TAMPER_PROMPT, tamper};
use super::forms::{self, is_form_prompt, talk};
use super::git::{GIT_PROMPT, look};
use super::help::HELP_PROMPT;
use super::lost::{self, LOST_PROMPT};
use super::models::BARE_ENV;
use super::models::{REFUSED, capabilities};
use super::opened::{is_open_prompt, open_or_work};
use super::organize;
use super::plan::{self, PLAN_PROMPT};
use super::plan_left;
use super::project_chat::{CHANGE_PROMPT, HEARD_PROMPT, change};
use super::rules::{TOLD_PROMPT, told};
use super::saved_chats::{REMEMBER_PROMPT, remember};
use super::search::{SEARCH_PROMPT_START, answer as search_answer};
use super::shell::{SHELL_COMMAND, SHELL_PROMPT};
use super::sign_in::ENDED_PROMPT;
use super::stop::{DEAF_PROMPT, LONG_BUILD, LONG_COMMAND_PROMPT, go_deaf};
use super::team::{is_team_prompt, work};
use super::team_asks;
use super::turn_mode::{IDLE_PROBE_FILE, PROBE_PROMPT, probe_mode};
use super::words::{AGAIN_PROMPT_START, WORDS_PROMPT_START, answer as words_answer, answer_again};
use super::{
    ASK_PROMPT, BACKEND, COST_MICROS, EXPLAIN_PROMPT_START, FAIL_PROMPT, FLOOD_DELTA_BYTES,
    FLOOD_DELTAS, FLOOD_PROMPT, GIT_HELPERS_ENV, INPUT_TOKENS, LOGIN_TARGET, LOGIN_TEXT,
    OUTPUT_TOKENS, PRIVATE_ENV, SILENT_PROMPT, STREAM_PROMPT, WAIT_PROMPT,
};

/// How long the fake agent takes from its words to its call.
const TO_WRITE_A_CALL: Duration = Duration::from_millis(500);

/// What it says of itself, before any session.
fn own(msg: &Value) -> Value {
    if msg["method"] == "driver/plan_usage" {
        plan_left::usage()
    } else {
        capabilities()
    }
}

/// The fake driver: speaks driver protocol v1 and reports what it sees.
pub fn run_fake_driver() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    let mut waiting: Option<Value> = None;
    // The waiting turn reports its tools' mode when cancelled; once a probe
    // ran, a cancel between turns writes that mode to a file instead.
    let (mut probe_turn, mut probing) = (false, false);
    let mut opened = Value::Null;
    let mut lines = stdin.lock().lines().map_while(Result::ok);
    while let Some(line) = lines.next() {
        let msg: Value = serde_json::from_str(&line).unwrap();
        let id = msg.get("id").cloned();
        let reply = |out: &mut std::io::Stdout, id: &Value, result: Value| {
            let resp = json!({ "jsonrpc": "2.0", "id": id, "result": result });
            writeln!(out, "{resp}").unwrap();
            out.flush().unwrap();
        };
        match msg["method"].as_str().unwrap_or_default() {
            "driver/prompt" if lost::is_lost(&msg, &opened) => lost::refuse(&mut out, id.as_ref()),
            _ if must_fail(&msg) => fail(&mut out, &msg),
            "driver/initialize" if sees_login_it_must_not() => fail(&mut out, &msg),
            "driver/initialize" | "driver/plan_usage" => reply(&mut out, &id.unwrap(), own(&msg)),
            "driver/session_open" => {
                opened = msg["params"].clone();
                reply(&mut out, &id.unwrap(), json!({ "sessionId": "s-1" }));
            }
            "driver/prompt" if msg["params"]["prompt"] == WAIT_PROMPT => waiting = id,
            "driver/prompt" if msg["params"]["prompt"] == DEAF_PROMPT => go_deaf(),
            "driver/prompt" if msg["params"]["prompt"] == PROBE_PROMPT => {
                (waiting, probe_turn, probing) = (id, true, true);
            }
            "driver/prompt" if organize::never_ends(&msg) => waiting = id,
            "driver/prompt" if explanation(&msg).is_some() => {
                emit(&mut out, &usage());
                say(&mut out, &id.unwrap(), &explanation(&msg).unwrap());
            }
            "driver/prompt" if msg["params"]["prompt"] == PLAN_PROMPT => {
                let stop = plan::turn(&msg, &mut |event| emit(&mut out, &event));
                reply(&mut out, &id.unwrap(), json!({ "stopReason": stop }));
            }
            "driver/prompt" if msg["params"]["prompt"] == STREAM_PROMPT => {
                for event in stream_events() {
                    emit(&mut out, &event);
                }
                reply(&mut out, &id.unwrap(), json!({ "stopReason": "end_turn" }));
            }
            "driver/prompt" if msg["params"]["prompt"] == FLOOD_PROMPT => {
                flood(&mut out, &id.unwrap());
            }
            "driver/prompt" if msg["params"]["prompt"] == ASK_PROMPT => {
                let ask = json!({ "jsonrpc": "2.0", "id": "driver-1",
                    "method": "driver/request_permission", "params": {
                        "sessionId": "s-1", "tool": "Bash", "summary": "Run: ls",
                        "input": { "command": "ls" }, "toolUseId": "t-1" } });
                writeln!(out, "{ask}").unwrap();
                out.flush().unwrap();
                let answer: Value = serde_json::from_str(&lines.next().unwrap()).unwrap();
                let decision = answer["result"]["decision"].as_str().unwrap_or("none");
                emit(
                    &mut out,
                    &json!({ "type": "text_delta", "text": format!("decision={decision}") }),
                );
                reply(&mut out, &id.unwrap(), json!({ "stopReason": "end_turn" }));
            }
            "driver/prompt" if access::needs_access(&msg["params"]["prompt"]) => {
                access::work(msg["params"]["prompt"].as_str().unwrap_or_default());
                say(&mut out, &id.unwrap(), "done");
            }
            "driver/prompt" if needs_a_command(&msg["params"]["prompt"]) => {
                let prompt = msg["params"]["prompt"].as_str().unwrap_or_default();
                team_asks::work(prompt, &mut || ask_permission(&mut out, &mut lines));
                say(&mut out, &id.unwrap(), "done");
            }
            "driver/prompt" if one_call(&msg).is_some() => {
                let (tool, arguments) = one_call(&msg).unwrap();
                say(&mut out, &id.unwrap(), &tool_answer(tool, &arguments));
            }
            "driver/prompt" if msg["params"]["prompt"] == SILENT_PROMPT => {
                reply(&mut out, &id.unwrap(), json!({ "stopReason": "end_turn" }));
            }
            "driver/prompt" => {
                give_reason(&mut out, &msg["params"]["prompt"]);
                emit(
                    &mut out,
                    &json!({ "type": "text_delta", "text": answer(&msg, &opened) }),
                );
                emit(&mut out, &usage());
                reply(&mut out, &id.unwrap(), json!({ "stopReason": "end_turn" }));
            }
            "driver/cancel" => {
                if let Some(id) = waiting.take() {
                    if std::mem::take(&mut probe_turn) {
                        let text = format!("mode={}", probe_mode());
                        emit(&mut out, &json!({ "type": "text_delta", "text": text }));
                    }
                    reply(&mut out, &id, json!({ "stopReason": "cancelled" }));
                } else if probing {
                    std::fs::write(IDLE_PROBE_FILE, probe_mode()).unwrap();
                }
            }
            _ => {}
        }
    }
}

/// The tool and its arguments, for a prompt that only calls one.
fn one_call(msg: &Value) -> Option<(&'static str, Value)> {
    let call = match msg["params"]["prompt"].as_str()? {
        SHELL_PROMPT => ("shell", json!({ "command": SHELL_COMMAND })),
        HELP_PROMPT => (TOOL_RUVI_HELP, json!({ "query": "undo" })),
        CHAT_PROMPT => (TOOL_CHAT_READ, json!({ "message": 1 })),
        _ => return None,
    };
    Some(call)
}

/// Whether `prompt` is for [`team_asks::work`]. An agent that talks in forms
/// hears the user's answer too, and that one is not for a command.
fn needs_a_command(prompt: &Value) -> bool {
    team_asks::needs_a_yes(prompt) && !is_form_prompt(prompt.as_str().unwrap_or_default())
}

/// Asks the daemon to let a command run, as a driver does, and answers with
/// the decision and its message.
fn ask_permission(out: &mut std::io::Stdout, lines: &mut impl Iterator<Item = String>) -> String {
    let summary = "Run a command";
    emit(
        out,
        &json!({ "type": "text_delta", "text": team_asks::REASON }),
    );
    emit(
        out,
        &json!({ "type": "tool_call", "tool": team_asks::TOOL, "summary": summary }),
    );
    let ask = json!({ "jsonrpc": "2.0", "id": "driver-2",
        "method": "driver/request_permission", "params": {
            "sessionId": "s-1", "tool": team_asks::TOOL, "summary": summary,
            "input": { "command": team_asks::COMMAND }, "toolUseId": "t-2" } });
    writeln!(out, "{ask}").unwrap();
    out.flush().unwrap();
    let answer: Value = serde_json::from_str(&lines.next().unwrap()).unwrap();
    let text = |field| answer["result"][field].as_str().unwrap_or_default();
    format!("{} {}", text("decision"), text("message"))
}

/// Writes why the agent sends the form that it sends for `prompt`.
fn give_reason(out: &mut std::io::Stdout, prompt: &Value) {
    if let Some(reason) = prompt.as_str().and_then(forms::reason) {
        emit(out, &json!({ "type": "text_delta", "text": reason }));
        // A model takes longer than this to write the call after it.
        std::thread::sleep(TO_WRITE_A_CALL);
    }
}

/// The answer to a prompt that needs no steps of its own, in the session
/// `opened` with.
fn answer(msg: &Value, opened: &Value) -> String {
    match msg["params"]["prompt"].as_str() {
        Some(GIT_PROMPT) => look(),
        Some(TAMPER_PROMPT) => tamper(),
        Some(PROPOSE_PROMPT | draft::TEAM_PLAN_PROMPT) => propose(),
        Some(prompt) if prompt.contains(draft::WOKEN_PROMPT_START) => draft::mend(),
        Some(CHANGE_PROMPT) => change(tool_answer),
        Some(REMEMBER_PROMPT) => remember(opened),
        Some(TOLD_PROMPT | LOST_PROMPT) => told(opened),
        Some(prompt) if prompt.ends_with(HEARD_PROMPT) => prompt.to_owned(),
        Some(prompt) if is_open_prompt(prompt) => open_or_work(prompt),
        Some(prompt) if is_form_prompt(prompt) => talk(prompt),
        Some(prompt) if is_shared_prompt(prompt) => work_on_shared(prompt),
        Some(prompt) if is_accepted_prompt(prompt) => read_code(prompt),
        Some(prompt) if is_team_prompt(prompt) => work(prompt),
        Some(LONG_COMMAND_PROMPT) => long_command(),
        _ => observations(&opened["mcp_servers"][0]),
    }
}

/// Runs a `cargo` command that does not end: a build script says that it
/// runs, then sleeps longer than any command may.
fn long_command() -> String {
    std::fs::create_dir_all("src").unwrap();
    std::fs::write("Cargo.toml", super::team::MANIFEST).unwrap();
    std::fs::write("src/lib.rs", "").unwrap();
    std::fs::write("build.rs", LONG_BUILD).unwrap();
    tool_answer(TOOL_SHELL_CARGO, &json!({ "args": ["check"] }))
}

/// What `tool` answers when called straight on the MCP socket.
pub fn tool_answer(tool: &str, arguments: &Value) -> String {
    let socket = PathBuf::from(ZONE_A_MCP_DIR).join(MCP_SOCKET_NAME);
    let mut stream = UnixStream::connect(socket).unwrap();
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": tool, "arguments": arguments } });
    writeln!(stream, "{request}").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    let answer: Value = serde_json::from_str(&line).unwrap();
    let Some(content) = answer["result"]["content"].as_array() else {
        return line;
    };
    let texts = content.iter().filter_map(|part| part["text"].as_str());
    texts.collect::<Vec<_>>().join("\n")
}

/// Sends more text than the daemon keeps and ends the turn `id`.
fn flood(out: &mut std::io::Stdout, id: &Value) {
    let delta = "x".repeat(FLOOD_DELTA_BYTES);
    for _ in 0..FLOOD_DELTAS {
        emit(out, &json!({ "type": "text_delta", "text": delta }));
    }
    let resp = json!({ "jsonrpc": "2.0", "id": id, "result": { "stopReason": "end_turn" } });
    writeln!(out, "{resp}").unwrap();
    out.flush().unwrap();
}

/// One of each kind of output.
fn stream_events() -> [Value; 4] {
    [
        json!({ "type": "text_delta", "text": "one " }),
        json!({ "type": "tool_call", "tool": "Bash", "summary": "Run: ls" }),
        json!({ "type": "text_delta", "text": "two" }),
        json!({ "type": "quota_exhausted", "provider_id": BACKEND, "reason": "slow down" }),
    ]
}

/// Error code of a turn that failed for no reason the harness knows.
const FAILED: i64 = -32000;

/// Whether the driver answers `msg` with an error.
fn must_fail(msg: &Value) -> bool {
    msg["params"]["prompt"] == FAIL_PROMPT
        || msg["params"]["prompt"] == ENDED_PROMPT
        || msg["params"]["model"] == REFUSED
}

/// The error code of that answer.
fn failure(msg: &Value) -> i64 {
    if msg["params"]["prompt"] == ENDED_PROMPT {
        NOT_SIGNED_IN
    } else {
        FAILED
    }
}

/// Reports usage, then fails the prompt `msg`.
fn fail(out: &mut std::io::Stdout, msg: &Value) {
    emit(out, &usage());
    let error = json!({ "code": failure(msg), "message": "the model call failed" });
    let resp = json!({ "jsonrpc": "2.0", "id": msg["id"], "error": error });
    writeln!(out, "{resp}").unwrap();
    out.flush().unwrap();
}

/// Answers the prompt `id` with `text` and ends the turn.
fn say(out: &mut std::io::Stdout, id: &Value, text: &str) {
    emit(out, &json!({ "type": "text_delta", "text": text }));
    let resp = json!({ "jsonrpc": "2.0", "id": id, "result": { "stopReason": "end_turn" } });
    writeln!(out, "{resp}").unwrap();
    out.flush().unwrap();
}

/// The answer to a question of the daemon about the agent's own work.
fn explanation(msg: &Value) -> Option<String> {
    let (prompt, mode) = (msg["params"]["prompt"].as_str()?, &msg["params"]["mode"]);
    if prompt.starts_with(WORDS_PROMPT_START) {
        return Some(words_answer(mode));
    }
    if prompt.starts_with(AGAIN_PROMPT_START) {
        return Some(answer_again(prompt));
    }
    if prompt.starts_with(SEARCH_PROMPT_START) {
        return Some(search_answer(prompt, mode));
    }
    if prompt.starts_with(EXPLAIN_PROMPT_START) {
        return Some(format!("mode={mode} {EXPLAIN_ANSWER}"));
    }
    organize::answer(prompt)
}

fn usage() -> Value {
    json!({ "type": "usage", "input_tokens": INPUT_TOKENS,
        "output_tokens": OUTPUT_TOKENS, "cost_micros": COST_MICROS })
}

fn emit(out: &mut std::io::Stdout, event: &Value) {
    let note = json!({ "jsonrpc": "2.0", "method": "driver/event", "params": event });
    writeln!(out, "{note}").unwrap();
    out.flush().unwrap();
}

fn observations(mcp_server: &Value) -> String {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let login_path = home.join(LOGIN_TARGET);
    let login = std::fs::read_to_string(&login_path).ok();
    let login_write = std::fs::OpenOptions::new().append(true).open(&login_path);
    let host_file = std::fs::read_dir(std::env::var_os(PRIVATE_ENV).unwrap_or_default());
    format!(
        "cwd={} login={} login_write={} home={} proxy={} host_file={} mcp_tools={} {}",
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
        super::home::probe(&home),
        std::env::var("HTTP_PROXY").unwrap_or_default(),
        if host_file.is_err() {
            "denied"
        } else {
            "readable"
        },
        mcp_tool_count(mcp_server),
        git_probe(),
    )
}

/// Runs `git` as an agent would: the first line of its output and its
/// status for a read and for a refused push, and whether git's helper copy
/// still runs; then the status of a `cargo install` and of `rustc`, which
/// only the shim refuses with the denied status.
fn git_probe() -> String {
    let ran = |args: &[&str]| {
        Command::new("git").args(args).output().map_or_else(
            |err| format!("error {err}"),
            |out| {
                let text = String::from_utf8_lossy(&out.stdout);
                let first = text.lines().next().unwrap_or_default().to_owned();
                format!("{first}:{}", out.status.code().unwrap_or(-1))
            },
        )
    };
    let helper = std::env::var_os(GIT_HELPERS_ENV).map(|dir| PathBuf::from(dir).join("git"));
    let helper_runs = helper.map_or("none", |git| {
        if Command::new(git).arg("--version").output().is_ok() {
            "runs"
        } else {
            "hidden"
        }
    });
    let cargo_install = Command::new("cargo")
        .args(["install", "ripgrep"])
        .output()
        .map_or(-1, |out| out.status.code().unwrap_or(-1));
    let rustc = Command::new("rustc")
        .arg("--version")
        .output()
        .map_or(-1, |out| out.status.code().unwrap_or(-1));
    format!(
        "git={} git_push={} git_helper={helper_runs} cargo_install={cargo_install} rustc={rustc}",
        ran(&["rev-parse", "--is-inside-work-tree"]),
        ran(&["push"]),
    )
}

/// Starts the MCP server the daemon named in `driver/session_open`, as an
/// agent would, and asks it for its tools; `-1` when that fails.
fn mcp_tool_count(server: &Value) -> i64 {
    let Some(command) = server["command"].as_str() else {
        return -1;
    };
    let args: Vec<&str> = server["args"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let Ok(mut child) = Command::new(command)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
    else {
        return -1;
    };
    let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let mut line = String::new();
    if let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take())
        && writeln!(stdin, "{ask}").is_ok()
    {
        let _ = std::io::BufReader::new(stdout).read_line(&mut line);
    }
    let _ = child.wait();
    serde_json::from_str::<Value>(&line)
        .ok()
        .and_then(|v| v["result"]["tools"].as_array().map(Vec::len))
        .map_or(-1, |n| i64::try_from(n).unwrap_or(-1))
}

/// Whether a driver that must run bare can read the user's login.
fn sees_login_it_must_not() -> bool {
    let Some(home) = std::env::var_os("HOME").filter(|_| std::env::var_os(BARE_ENV).is_some())
    else {
        return false;
    };
    Path::new(&home).join(LOGIN_TARGET).exists()
}
