//! The plugin's answers to Ruvi's messages, and `:harness` routed over
//! `daemon.sock` to `ruvi-harnessd`.

#[cfg(unix)]
use std::io::{BufRead, BufReader, Write};
use std::process::Command;

use serde_json::json;

use super::*;

fn plugin() -> (Plugin, mpsc::UnboundedReceiver<Value>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (Plugin::new(Host::new(tx)), rx)
}

pub(super) fn initialize(
    plugin: &mut Plugin,
    granted: &[&str],
    data: &std::path::Path,
    root: &Value,
) {
    plugin.handle(
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": 1, "ruviVersion": "0.1.0", "name": "ruvi-harness",
        "granted": granted, "dataDir": data, "root": root,
        "config": { "checkpoint_message": "Saved" } } }),
    );
    // These tests have their own daemon, or none: how one is started is
    // tested in `daemon_tests.rs`.
    #[cfg(unix)]
    if let Some(session) = &mut plugin.session {
        session.daemon = session.daemon.passive();
    }
}

#[tokio::test]
async fn initialize_answers_protocol_1_and_subscribes_to_writes() {
    let (mut plugin, mut rx) = plugin();
    let data = tempfile::tempdir().unwrap();
    let required: Vec<&str> = REQUIRED_GRANTS
        .iter()
        .copied()
        .map(Capability::name)
        .collect();
    initialize(&mut plugin, &required, data.path(), &json!("/p"));
    let answer = rx.recv().await.unwrap();
    assert_eq!(answer["id"], 1);
    assert_eq!(
        answer["result"],
        json!({ "protocolVersion": 1, "subscribe": ["BufWritePost"] })
    );
    let session = plugin.session.as_ref().unwrap();
    assert_eq!(session.data_dir, data.path());
    assert_eq!(session.root.as_deref(), Some(std::path::Path::new("/p")));
    assert_eq!(plugin.problems, [] as [String; 0]);
}

#[tokio::test]
async fn unknown_requests_get_method_not_found() {
    let (mut plugin, mut rx) = plugin();
    plugin.handle(&json!({ "jsonrpc": "2.0", "id": 2, "method": "ui/key", "params": {} }));
    assert_eq!(rx.recv().await.unwrap()["error"]["code"], METHOD_NOT_FOUND);
}

/// Ruvi starts the plugin in every window (decision 0053).
#[tokio::test]
async fn with_teams_off_the_start_says_and_does_nothing() {
    let (mut plugin, mut rx) = plugin();
    let data = tempfile::tempdir().unwrap();
    initialize(&mut plugin, &["listen-local"], data.path(), &json!("/p"));
    let _ = rx.recv().await;
    plugin.handle(&json!({ "method": "initialized" }));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn with_teams_on_problems_are_told_at_the_start() {
    let (mut plugin, mut rx) = plugin();
    plugin.handle(&json!({ "id": 1, "method": "initialize", "params": {
        "protocolVersion": 1, "ruviVersion": "0.1.0", "name": "ruvi-harness",
        "granted": ["listen-local"], "dataDir": "/d", "root": null,
        "config": { "teams": true } } }));
    let _ = rx.recv().await;
    plugin.handle(&json!({ "method": "initialized" }));
    assert_eq!(rx.recv().await.unwrap()["method"], "log");
}

#[tokio::test]
async fn missing_grants_are_logged_on_the_first_use() {
    let (mut plugin, mut rx) = plugin();
    let data = tempfile::tempdir().unwrap();
    initialize(&mut plugin, &["listen-local"], data.path(), &json!("/p"));
    let _ = rx.recv().await;
    plugin.handle(&json!({ "method": "initialized" }));
    plugin.handle(&json!({ "id": 3, "method": "command/run",
        "params": { "name": "Nope", "args": "" } }));
    assert_eq!(rx.recv().await.unwrap()["result"], Value::Null);
    let logged = rx.recv().await.unwrap();
    assert_eq!(
        logged["method"], "log",
        "no ui grant, so it goes to the log"
    );
    let message = logged["params"]["message"].as_str().unwrap();
    assert!(
        message.contains("ui, review, editor-read, project-read"),
        "{message}"
    );
}

#[tokio::test]
async fn shutdown_answers_and_exit_stops_the_loop() {
    let (mut plugin, mut rx) = plugin();
    plugin.handle(&json!({ "id": 2, "method": "shutdown" }));
    assert_eq!(rx.recv().await.unwrap()["result"], Value::Null);
    assert_eq!(plugin.handle(&json!({ "method": "exit" })), Flow::Exit);
}

#[tokio::test]
async fn bad_arguments_answer_at_once_and_explain() {
    let (mut plugin, mut rx) = plugin();
    let data = tempfile::tempdir().unwrap();
    initialize(&mut plugin, &[], data.path(), &json!("/p"));
    let _ = rx.recv().await;
    plugin.handle(&json!({ "id": 3, "method": "command/run",
        "params": { "name": "Harness", "args": "launch" } }));
    assert_eq!(rx.recv().await.unwrap()["result"], Value::Null);
    let logged = rx.recv().await.unwrap();
    let message = logged["params"]["message"].as_str().unwrap();
    assert!(
        message.starts_with("unknown subcommand"),
        "expected unprefixed error message, got: {message}"
    );
}

/// The home opens from the command and from Ruvi's `home/show`, which puts
/// it in the place of the empty tab.
#[cfg(unix)]
#[tokio::test]
async fn the_command_and_ruvi_open_the_home() {
    let command = json!({ "id": 3, "method": "command/run",
        "params": { "name": "Harness", "args": "" } });
    let show = json!({ "method": "home/show", "params": {} });
    for (message, at_start) in [(command, false), (show, true)] {
        let (mut plugin, mut rx) = plugin();
        let data = tempfile::tempdir().unwrap();
        initialize(&mut plugin, &["ui"], data.path(), &json!("/p"));
        plugin.handle(&message);
        let open = loop {
            let sent = rx.recv().await.unwrap();
            if sent["method"] == methods::TAB_OPEN {
                break sent;
            }
        };
        assert_eq!(open["params"]["home"], true);
        assert_eq!(
            open["params"]["atStart"].as_bool().unwrap_or(false),
            at_start
        );
    }
}

#[tokio::test]
async fn agent_warns_clearly_when_daemon_is_not_running() {
    let (mut plugin, mut rx) = plugin();
    let data = tempfile::tempdir().unwrap();
    initialize(&mut plugin, &[], data.path(), &json!(data.path()));
    let _ = rx.recv().await;
    plugin.handle(&json!({ "id": 5, "method": "command/run",
        "params": { "name": "Harness", "args": "list" } }));
    assert_eq!(rx.recv().await.unwrap()["result"], Value::Null);
    let logged = rx.recv().await.unwrap();
    assert_eq!(logged["params"]["level"], "warn");
    let message = logged["params"]["message"].as_str().unwrap();
    assert!(message.contains("service is not running"), "{message}");
}

#[cfg(unix)]
#[tokio::test]
async fn agent_new_creates_a_worktree_via_daemon_socket() {
    use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
    use ruvi_harnessd::supervisor::{GlobalQuotas, Supervisor};

    let (mut plugin, mut rx) = plugin();
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("project");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&repo).unwrap();
    for args in [
        &["init", "--quiet"][..],
        &["commit", "--quiet", "--allow-empty", "-m", "i"],
    ] {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .status()
            .unwrap()
            .success();
        assert!(ok);
    }

    let listener = DaemonSocket::bind(data.join(DEFAULT_SOCKET_NAME)).unwrap();
    let sup = Supervisor::new(&data, GlobalQuotas::default());
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept_verified().unwrap();
        let mut writer = stream.try_clone().unwrap();
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if let Some(resp) = sup.handle_request(&msg) {
                writeln!(writer, "{resp}").unwrap();
                writer.flush().unwrap();
            }
        }
    });

    initialize(&mut plugin, &[], &data, &json!(repo));
    let _ = rx.recv().await;
    plugin.handle(&json!({ "id": 4, "method": "command/run",
        "params": { "name": "Harness", "args": "new claude" } }));
    assert_eq!(rx.recv().await.unwrap()["result"], Value::Null);
    let logged = rx.recv().await.unwrap();
    server.join().unwrap();
    let message = logged["params"]["message"].as_str().unwrap();
    assert_eq!(
        message,
        "claude-1: new worktree on branch ruvi/agent/claude-1"
    );
}

/// Runs `:harness prompt` against a fake daemon that asks about one tool, and
/// answers Ruvi's dialog with `choice`. Returns the shown message.
#[cfg(unix)]
async fn prompt_with_dialog_answer(choice: &str) -> String {
    use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};

    let (mut plugin, mut rx) = plugin();
    let tmp = tempfile::tempdir().unwrap();
    let listener = DaemonSocket::bind(tmp.path().join(DEFAULT_SOCKET_NAME)).unwrap();
    let daemon = std::thread::spawn(move || {
        let (stream, _) = listener.accept_verified().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["method"], "agent/prompt");
        assert_eq!(request["params"]["confirm"], true);
        assert_eq!(
            request["params"]["diagnostics"],
            json!([{ "message": "m" }])
        );
        let ask = json!({ "jsonrpc": "2.0", "id": "daemon-ask-1", "method": "agent/confirm",
            "params": { "id": "a-1", "backend": "claude", "tool": "Bash",
                "summary": "Run: ls", "input": "", "timeoutSecs": 60 } });
        writeln!(writer, "{ask}").unwrap();
        line.clear();
        reader.read_line(&mut line).unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        let text = format!("allow={}", answer["result"]["allow"]);
        let done = json!({ "jsonrpc": "2.0", "id": request["id"],
            "result": { "text": text, "report": {}, "proxyKilled": false } });
        writeln!(writer, "{done}").unwrap();
    });

    initialize(&mut plugin, &["ui"], tmp.path(), &json!("/p"));
    let _ = rx.recv().await;
    plugin.handle(&json!({ "id": 4, "method": "command/run",
        "params": { "name": "Harness", "args": "prompt a-1 list files" } }));
    assert_eq!(rx.recv().await.unwrap()["result"], Value::Null);
    // The prompt carries what Ruvi's LSP reports (cartography design §3).
    let read = rx.recv().await.unwrap();
    assert_eq!(read["method"], "editor/diagnostics");
    plugin.handle(&json!({ "id": read["id"], "result": { "diagnostics": [{ "message": "m" }] } }));
    let dialog = rx.recv().await.unwrap();
    assert_eq!(dialog["method"], "ui/confirm");
    assert_eq!(dialog["params"]["title"], "Agent a-1: allow Bash?");
    assert_eq!(dialog["params"]["cancelId"], "deny");
    plugin.handle(&json!({ "id": dialog["id"], "result": { "choice": choice } }));
    let shown = rx.recv().await.unwrap();
    daemon.join().unwrap();
    assert_eq!(shown["method"], "ui/notify");
    shown["params"]["message"].as_str().unwrap().to_owned()
}

#[cfg(unix)]
#[tokio::test]
async fn prompts_ask_ruvis_dialog_before_a_tool_runs() {
    assert_eq!(prompt_with_dialog_answer("allow").await, "a-1: allow=true");
    assert_eq!(prompt_with_dialog_answer("deny").await, "a-1: allow=false");
}

async fn complete(
    plugin: &mut Plugin,
    rx: &mut mpsc::UnboundedReceiver<Value>,
    args: &str,
) -> Value {
    plugin.handle(&json!({ "id": 9, "method": "command/complete",
        "params": { "name": "Harness", "args": args } }));
    let answer = rx.recv().await.unwrap();
    assert_eq!(answer["id"], 9);
    answer
}

#[tokio::test]
async fn completion_without_a_daemon_or_values_answers_an_empty_list() {
    let (mut plugin, mut rx) = plugin();
    let data = tempfile::tempdir().unwrap();
    initialize(&mut plugin, &[], data.path(), &json!(data.path()));
    let _ = rx.recv().await;
    // No daemon is listening: completion is a help, so no error either.
    assert_eq!(
        complete(&mut plugin, &mut rx, "open ").await["result"],
        json!({ "items": [] })
    );
    // `new` takes a free name; there is nothing to ask.
    assert_eq!(
        complete(&mut plugin, &mut rx, "new ").await["result"],
        json!({ "items": [] })
    );
}

#[tokio::test]
async fn completion_rejects_params_it_cannot_read() {
    let (mut plugin, mut rx) = plugin();
    plugin.handle(&json!({ "id": 9, "method": "command/complete", "params": { "args": 3 } }));
    assert_eq!(rx.recv().await.unwrap()["error"]["code"], INVALID_PARAMS);
}

#[cfg(unix)]
#[tokio::test]
async fn completion_asks_the_daemon_for_worktrees_and_backends() {
    use ruvi_harnessd::config::HarnessConfig;
    use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
    use ruvi_harnessd::supervisor::Supervisor;

    let (mut plugin, mut rx) = plugin();
    let tmp = tempfile::tempdir().unwrap();
    let (repo, data) = (tmp.path().join("project"), tmp.path().join("data"));
    std::fs::create_dir_all(&repo).unwrap();
    for args in [
        &["init", "--quiet"][..],
        &["commit", "--quiet", "--allow-empty", "-m", "i"],
    ] {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .status()
            .unwrap()
            .success();
        assert!(ok);
    }
    let mut config = HarnessConfig::default();
    config.agents.insert(
        "claude".to_owned(),
        serde_json::from_value(json!({ "kind": "driver", "command": ["/bin/d"] })).unwrap(),
    );
    let sup = Supervisor::with_config(&data, config);
    let new = sup.handle_request(
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "worktree/new",
        "params": { "repoPath": repo, "agent": "claude" } }),
    );
    assert!(new.unwrap().get("result").is_some());

    let listener = DaemonSocket::bind(data.join(DEFAULT_SOCKET_NAME)).unwrap();
    // One connection per completion request, as `DaemonClient` opens them.
    let server = std::thread::spawn(move || {
        for _ in 0..3 {
            let (stream, _) = listener.accept_verified().unwrap();
            let mut writer = stream.try_clone().unwrap();
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                if let Some(resp) = sup.handle_request(&msg) {
                    writeln!(writer, "{resp}").unwrap();
                    writer.flush().unwrap();
                }
            }
        }
    });

    initialize(&mut plugin, &[], &data, &json!(repo));
    let _ = rx.recv().await;
    let worktrees = complete(&mut plugin, &mut rx, "open ").await;
    assert_eq!(
        worktrees["result"]["items"],
        json!([{ "name": "claude-1", "desc": "ruvi/agent/claude-1" }])
    );
    let backends = complete(&mut plugin, &mut rx, "start cl").await;
    assert_eq!(
        backends["result"]["items"],
        json!([{ "name": "claude", "desc": "driver agent" }])
    );
    // Nothing runs, so `stop` has no agents to offer.
    let running = complete(&mut plugin, &mut rx, "stop ").await;
    assert_eq!(running["result"]["items"], json!([]));
    server.join().unwrap();
}

/// The chat tab is a Ruvi screen: without the `ui` grant there is none, and
/// the plugin says why instead of prompting the agent blind.
#[tokio::test]
async fn chat_needs_the_ui_grant() {
    let (mut plugin, mut rx) = plugin();
    let data = tempfile::tempdir().unwrap();
    initialize(&mut plugin, &[], data.path(), &json!("/p"));
    let _ = rx.recv().await;
    plugin.handle(&json!({ "id": 6, "method": "command/run",
        "params": { "name": "Harness", "args": "chat" } }));
    assert_eq!(rx.recv().await.unwrap()["result"], Value::Null);
    let logged = rx.recv().await.unwrap();
    assert_eq!(logged["params"]["level"], "warn");
    let message = logged["params"]["message"].as_str().unwrap();
    assert_eq!(message, ":harness chat needs the ui grant");
}

/// With `ui` but no daemon, `chat` warns that the daemon is down and opens
/// no tab.
#[cfg(unix)]
#[tokio::test]
async fn chat_without_a_daemon_opens_no_tab() {
    let (mut plugin, mut rx) = plugin();
    let data = tempfile::tempdir().unwrap();
    initialize(&mut plugin, &["ui"], data.path(), &json!("/p"));
    let _ = rx.recv().await;
    plugin.handle(&json!({ "id": 7, "method": "command/run",
        "params": { "name": "Harness", "args": "chat" } }));
    assert_eq!(rx.recv().await.unwrap()["result"], Value::Null);
    let shown = rx.recv().await.unwrap();
    assert_eq!(shown["method"], "ui/notify");
    assert_eq!(shown["params"]["level"], "warn");
    let message = shown["params"]["message"].as_str().unwrap();
    assert!(message.contains("service is not running"), "{message}");
}

#[tokio::test]
async fn host_close_wakes_pending_waiters() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let host = Host::new(tx);
    let call = tokio::spawn({
        let host = host.clone();
        async move { host.request::<_, Value>("review/propose", &json!({})).await }
    });
    let _sent = rx.recv().await.unwrap();
    host.close();
    let err = call.await.unwrap().unwrap_err();
    assert!(err.message.contains("gone"), "{err}");
    assert_eq!(rx.recv().await.unwrap(), Value::Null);
}

#[cfg(unix)]
#[tokio::test]
async fn sign_in_command_opens_list_and_targeted_agent() {
    use ruvi_harnessd::socket::DEFAULT_SOCKET_NAME;
    let dir = tempfile::tempdir().unwrap();
    crate::test_daemon::serve(dir.path().join(DEFAULT_SOCKET_NAME), |request| {
        let sign_ins = json!([
            { "agent": "claude", "name": "Claude", "program": "Claude Code", "keptIn": "/k1" },
            { "agent": "codex", "name": "Codex", "program": "Codex CLI", "keptIn": "/k2" }
        ]);
        Some(json!([{ "id": request["id"], "result": { "signIns": sign_ins } }]))
    });
    let (mut plugin, mut rx) = plugin();
    initialize(&mut plugin, &["ui"], dir.path(), &json!("/p"));
    let _ = rx.recv().await;
    plugin.handle(&json!({ "id": 10, "method": "command/run",
        "params": { "name": "Harness", "args": "sign-in" } }));
    assert_eq!(rx.recv().await.unwrap()["result"], Value::Null);
    let opened = rx.recv().await.unwrap();
    assert_eq!(opened["method"], methods::UI_OPEN);
    assert_eq!(opened["params"]["title"], "Sign-ins");
    plugin.handle(&json!({ "id": opened["id"], "result": { "view": 7 } }));

    plugin.handle(&json!({ "id": 11, "method": "command/run",
        "params": { "name": "Harness", "args": "sign-in codex" } }));
    assert_eq!(rx.recv().await.unwrap()["result"], Value::Null);
    let updated = rx.recv().await.unwrap();
    assert_eq!(updated["method"], methods::UI_UPDATE);
    assert_eq!(updated["params"]["view"], 7);
    assert_eq!(updated["params"]["title"], "Set up Codex for the agents");
}
