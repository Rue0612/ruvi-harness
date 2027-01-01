//! Tests for the per-agent MCP socket and the agent's narrowed tool set.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

use collective::capsule::TaskCapsule;
use collective::mcp::{INVALID_PARAMS, METHOD_NOT_FOUND, McpHandler, TOOL_READ_CAPSULE};
use collective::store::CollectiveStore;
use serde_json::{Value, json};

use super::*;
use crate::agent_mcp_service::AgentCapsuleTools;
use crate::agent_output_read::TOOL_OUTPUT_READ;
use crate::socket::{SOCKET_DIR_MODE, SOCKET_FILE_MODE};

const AGENT: &str = "agent-a";
const OTHER_AGENT: &str = "agent-b";
/// Permission bits of a mode.
const MODE_BITS: u32 = 0o777;

/// A service that records who each message came from.
#[derive(Default)]
struct Recorder(Mutex<Vec<McpCaller>>);

impl AgentToolService for Recorder {
    fn handle(&self, caller: &McpCaller, message: &Value) -> Option<Value> {
        self.0.lock().unwrap().push(caller.clone());
        let id = message.get("id")?;
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": {} }))
    }
}

fn capsule_tools(store: &CollectiveStore) -> Arc<dyn AgentToolService> {
    Arc::new(AgentCapsuleTools::new(McpHandler::new(store.clone())))
}

/// Sends `message` as one line and reads one answer line.
fn round_trip(stream: &UnixStream, message: &Value) -> Value {
    let mut writer = stream;
    writeln!(writer, "{message}").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

/// `true` once the daemon closed `stream` (EOF or reset).
fn closed(stream: &mut UnixStream) -> bool {
    let mut byte = [0_u8; 1];
    stream.read(&mut byte).map_or(true, |n| n == 0)
}

/// The socket and its directory are owner-only, so only the agent's Zone A
/// mount (and the same user) can reach it, and stop leaves nothing behind:
/// the socket file is gone and open connections are ended.
#[test]
fn socket_is_private_and_removed_on_shutdown() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("mcp").join("mcp.sock");
    let mut server = AgentMcpServer::start(&path, AGENT, Arc::new(Recorder::default())).unwrap();
    let dir_mode = std::fs::metadata(path.parent().unwrap())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(dir_mode & MODE_BITS, SOCKET_DIR_MODE);
    let meta = std::fs::symlink_metadata(&path).unwrap();
    assert!(meta.file_type().is_socket());
    assert_eq!(meta.permissions().mode() & MODE_BITS, SOCKET_FILE_MODE);

    let mut open = UnixStream::connect(&path).unwrap();
    round_trip(
        &open,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }),
    );
    server.shutdown();
    assert!(!path.exists(), "socket removed on stop");
    assert!(closed(&mut open), "open connections end on stop");
}

/// An agent sees only the allowlisted tools, over the real socket.
#[test]
fn tools_list_over_the_socket() {
    let tmp = tempfile::tempdir().unwrap();
    let store = CollectiveStore::new(tmp.path().join("data"));
    let path = tmp.path().join("mcp").join("mcp.sock");
    let _server = AgentMcpServer::start(&path, AGENT, capsule_tools(&store)).unwrap();
    let stream = UnixStream::connect(&path).unwrap();

    let init = round_trip(
        &stream,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "collective");
    let list = round_trip(
        &stream,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    );
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, [TOOL_OUTPUT_READ]);
}

/// A message over the size bound is answered with an error and the
/// connection is closed, so an agent cannot make the daemon buffer without
/// limit.
#[test]
fn oversized_message_is_rejected_and_the_connection_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("mcp").join("mcp.sock");
    let _server = AgentMcpServer::start(&path, AGENT, Arc::new(Recorder::default())).unwrap();
    let mut stream = UnixStream::connect(&path).unwrap();
    let mut huge = vec![b'x'; MAX_MCP_MESSAGE_BYTES + 1];
    huge.push(b'\n');
    // The daemon may close before reading the last bytes.
    let _ = stream.write_all(&huge);
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).unwrap();
    let answer: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(answer["error"]["code"], INVALID_REQUEST, "{answer}");
    assert!(closed(&mut stream));
}

/// The caller comes from the socket: `agent_id` or `trust` fields in a
/// request, anywhere, never change who the daemon thinks is asking.
#[test]
fn request_fields_do_not_change_the_caller() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("mcp").join("mcp.sock");
    let recorder = Arc::new(Recorder::default());
    let _server = AgentMcpServer::start(&path, AGENT, recorder.clone()).unwrap();
    let stream = UnixStream::connect(&path).unwrap();
    round_trip(
        &stream,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "agent_id": OTHER_AGENT, "trust": "user",
            "params": { "name": TOOL_READ_CAPSULE, "agent_id": OTHER_AGENT,
                "_meta": { "agent_id": OTHER_AGENT, "trust": "user" },
                "arguments": { "task_id": OTHER_AGENT, "agent_id": OTHER_AGENT } } }),
    );
    let seen = recorder.0.lock().unwrap().clone();
    assert_eq!(seen, [McpCaller::new(AGENT)]);
}

/// One agent cannot hold more than [`MAX_MCP_CONNECTIONS`] connections, so it
/// cannot exhaust the daemon's threads.
#[test]
fn connections_beyond_the_limit_are_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("mcp").join("mcp.sock");
    let _server = AgentMcpServer::start(&path, AGENT, Arc::new(Recorder::default())).unwrap();
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
    let held: Vec<UnixStream> = (0..MAX_MCP_CONNECTIONS)
        .map(|_| {
            let stream = UnixStream::connect(&path).unwrap();
            round_trip(&stream, &ping);
            stream
        })
        .collect();
    let mut extra = UnixStream::connect(&path).unwrap();
    assert!(closed(&mut extra));
    drop(held);
}

/// An agent reads none, not even its own, and another task's is refused as
/// such.
#[test]
fn an_agent_is_not_offered_capsules() {
    let tmp = tempfile::tempdir().unwrap();
    let store = CollectiveStore::new(tmp.path());
    for id in [AGENT, OTHER_AGENT] {
        store
            .save_capsule(&TaskCapsule::new(id, "goal").unwrap())
            .unwrap();
    }
    let tools = capsule_tools(&store);
    let caller = McpCaller::new(AGENT);
    let read = |task: &str| {
        tools
            .handle(
                &caller,
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": TOOL_READ_CAPSULE, "arguments": { "task_id": task } } }),
            )
            .unwrap()
    };
    assert_eq!(read(AGENT)["error"]["code"], METHOD_NOT_FOUND);
    assert_eq!(read(OTHER_AGENT)["error"]["code"], INVALID_PARAMS);
    let list = tools
        .handle(
            &caller,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": collective::mcp::TOOL_LIST_CAPSULES } }),
        )
        .unwrap();
    assert!(
        list.get("error").is_some(),
        "listing every capsule is not an agent tool"
    );
}

/// Each agent's service keeps its own outputs: a handle from one agent's
/// command reads back there and names nothing in another agent's service.
#[test]
fn an_agent_reads_only_its_own_outputs() {
    let tmp = tempfile::tempdir().unwrap();
    let store = CollectiveStore::new(tmp.path());
    let own = AgentCapsuleTools::new(McpHandler::new(store.clone()));
    let other = AgentCapsuleTools::new(McpHandler::new(store));
    let handle = own.store_output("compiled\nfinished");
    let read = |tools: &AgentCapsuleTools, caller: &str| {
        tools
            .handle(
                &McpCaller::new(caller),
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": TOOL_OUTPUT_READ, "arguments": { "handle": handle } } }),
            )
            .unwrap()
    };
    let mine = read(&own, AGENT);
    assert_eq!(
        mine["result"]["content"][0]["text"],
        "compiled\nfinished\n[lines 1-2 of 2]"
    );
    assert_eq!(read(&other, OTHER_AGENT)["result"]["isError"], true);
}

/// Through the agent's service, `shell_cargo` answers compactly with a
/// handle, and `output_read` on that handle returns the full output.
#[test]
fn shell_cargo_answers_with_a_readable_handle() {
    use crate::agent_shell_cargo::{ShellCargo, TOOL_SHELL_CARGO, TurnMode};
    use crate::agent_zone_c::{CommandConsole, ConsoleRun, EXIT_CODE_META};

    #[derive(Debug)]
    struct Fmt;
    impl CommandConsole for Fmt {
        fn run(&self, _args: &[String]) -> Result<ConsoleRun, String> {
            Ok(ConsoleRun {
                exit_code: Some(1),
                stdout: "Diff in src/lib.rs\n".to_owned(),
                stderr: String::new(),
                timed_out: false,
                ..ConsoleRun::default()
            })
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let store = CollectiveStore::new(tmp.path().join("data"));
    let tool = ShellCargo::new(
        Box::new(Fmt),
        tmp.path().to_path_buf(),
        Arc::new(TurnMode::default()),
    );
    let tools = AgentCapsuleTools::new(McpHandler::new(store)).with_shell_cargo(tool);
    let caller = McpCaller::new(AGENT);
    let call = |name: &str, arguments: Value| {
        tools
            .handle(
                &caller,
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": name, "arguments": arguments } }),
            )
            .unwrap()
    };
    let answer = call(TOOL_SHELL_CARGO, json!({ "args": ["fmt", "--check"] }));
    assert_eq!(
        answer["result"]["content"][0]["text"],
        "Diff in src/lib.rs\ncargo exited with status 1\nfull output: output_read out-1"
    );
    // The command shims read the exit status here, not from the text.
    assert_eq!(answer["result"]["_meta"][EXIT_CODE_META], 1);
    let full = call(TOOL_OUTPUT_READ, json!({ "handle": "out-1" }));
    assert_eq!(
        full["result"]["content"][0]["text"],
        "Diff in src/lib.rs\n[lines 1-1 of 1]"
    );
}

/// `lsp_diagnostics` is listed and callable once the supervisor gives the
/// agent its diagnostics store, and serves what the last prompt carried.
#[test]
fn lsp_diagnostics_serves_the_store_it_was_given() {
    use crate::agent_diagnostics::{EditorDiagnostics, TOOL_LSP_DIAGNOSTICS};

    let tmp = tempfile::tempdir().unwrap();
    let store = CollectiveStore::new(tmp.path().join("data"));
    let diagnostics = Arc::new(EditorDiagnostics::new("/w".into()));
    diagnostics.replace(Some(
        &json!([{ "buffer": 1, "path": "/w/a.rs", "line": 0, "col": 0,
        "endLine": 0, "endCol": 1, "severity": "error", "message": "boom" }]),
    ));
    let tools = AgentCapsuleTools::new(McpHandler::new(store)).with_diagnostics(diagnostics);
    let caller = McpCaller::new(AGENT);
    let list = tools
        .handle(
            &caller,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        )
        .unwrap();
    assert!(
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == TOOL_LSP_DIAGNOSTICS)
    );
    let answer = tools
        .handle(
            &caller,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": TOOL_LSP_DIAGNOSTICS, "arguments": {} } }),
        )
        .unwrap();
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.ends_with("editor diagnostics: 1 error, 0 warnings, 0 other\na.rs:1:1: error: boom")
    );
}

/// The file tools are listed once the supervisor gives them, the same ones in
/// Plan and Build turns (decision 0104), and a long list is read on through its handle.
#[test]
fn file_tools_are_served_and_long_lists_have_a_handle() {
    use std::fmt::Write as _;

    use crate::agent_file_create::{FileCreates, FileCreator, TOOL_CREATE_FILE};
    use crate::agent_file_search::{FileSearch, TOOL_LIST_FILES, TOOL_SEARCH_TEXT};
    use crate::agent_shell_cargo::TurnMode;
    use crate::agent_surgical::{FileReader, SurgicalReads};
    use crate::agent_zone_c::{CommandConsole, ConsoleRun};
    use ruvi_harness_sandbox::ExecutionMode;

    /// Lists 500 files, and stands in for what the test does not reach.
    #[derive(Debug)]
    struct ManyFiles;
    impl CommandConsole for ManyFiles {
        fn run(&self, _args: &[String]) -> Result<ConsoleRun, String> {
            let mut stdout = String::new();
            for n in 0..500 {
                write!(stdout, "H f{n:03}\0").unwrap();
            }
            Ok(ConsoleRun {
                exit_code: Some(0),
                stdout,
                ..ConsoleRun::default()
            })
        }
    }
    impl FileReader for ManyFiles {
        fn read(&self, _path: &str, _limit: u32) -> Result<Vec<u8>, String> {
            Err("not read".to_owned())
        }
    }
    impl FileCreator for ManyFiles {
        fn create(&self, _path: &str, _bytes: &[u8]) -> Result<(), String> {
            Err("not created".to_owned())
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let mode = Arc::new(TurnMode::default());
    let reads = Arc::new(SurgicalReads::new(Box::new(ManyFiles), root.clone(), None));
    let creates = FileCreates::new(
        reads,
        Box::new(ManyFiles),
        crate::git::Git::in_dir(&root),
        Arc::clone(&mode),
    );
    let tools = AgentCapsuleTools::new(McpHandler::new(CollectiveStore::new(root.join("data"))))
        .with_file_search(FileSearch::new(Box::new(ManyFiles), root))
        .with_file_creates(creates);
    let send = |method: &str, params: Value| {
        let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        tools.handle(&McpCaller::new(AGENT), &message).unwrap()
    };
    let list = || send("tools/list", json!({}))["result"]["tools"].clone();
    let in_plan = list();
    for name in [TOOL_LIST_FILES, TOOL_SEARCH_TEXT, TOOL_CREATE_FILE] {
        let listed = in_plan.as_array().unwrap();
        assert!(listed.iter().any(|tool| tool["name"] == name), "{name}");
    }
    let new = json!({ "name": TOOL_CREATE_FILE, "arguments": { "path": "a", "text": "x\n" } });
    let refused = send("tools/call", new);
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(refused.to_string().contains("Plan mode"), "{refused}");
    mode.set(ExecutionMode::Build);
    assert_eq!(list(), in_plan);

    let answer = send("tools/call", json!({ "name": TOOL_LIST_FILES }));
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("files: 500\nf000\n"), "{text}");
    assert!(
        text.ends_with("next offset 201]\nfull output: output_read out-1"),
        "{text}"
    );
}

/// `allowed_command` is always there, and a run has a handle and an exit status like any other.
#[cfg(unix)]
#[test]
fn allowed_command_lists_and_runs() {
    use std::path::PathBuf;
    use std::time::SystemTime;

    use crate::agent_shell_cargo::TurnMode;
    use crate::agent_zone_c::{ConsoleRun, EXIT_CODE_META};
    use crate::allowed::command::ExactCommand;
    use crate::allowed::requests::{AccessRequests, Who};
    use crate::allowed::store::AllowedCommands;
    use crate::allowed::tool::{
        AllowedCommandTool, AllowedIn, CommandRunner, TOOL_ALLOWED_COMMAND,
    };
    use ruvi_harness_sandbox::ExecutionMode;

    #[derive(Debug)]
    struct Says;
    impl CommandRunner for Says {
        fn run(&self, _: &ExactCommand, _: &[(&str, &str)]) -> Result<ConsoleRun, String> {
            Ok(ConsoleRun {
                exit_code: Some(0),
                stdout: "fine\n".to_owned(),
                ..ConsoleRun::default()
            })
        }
    }

    struct Nobody;

    impl crate::allowed::request_tool::AskAccess for Nobody {
        fn ask(&self, _: collective::team::Call) {}
    }

    let tmp = tempfile::tempdir().unwrap();
    let store = AllowedCommands::new(tmp.path());
    let project = AllowedIn {
        store: store.clone(),
        requests: AccessRequests::default(),
        who: Who {
            root: PathBuf::from("/project"),
            agent: "claude-1".to_owned(),
        },
        worktree: tmp.path().to_path_buf(),
        asks: Arc::new(Nobody),
    };
    let mode = Arc::new(TurnMode::default());
    mode.set(ExecutionMode::Build);
    let tool = AllowedCommandTool::new(project.clone(), Box::new(Says), mode);
    let data = CollectiveStore::new(tmp.path().join("data"));
    let tools = AgentCapsuleTools::new(McpHandler::new(data)).with_allowed(tool);
    let send = |method: &str, params: Value| {
        let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        tools.handle(&McpCaller::new(AGENT), &message).unwrap()
    };
    let offered = || {
        let list = send("tools/list", json!({}));
        let listed = list["result"]["tools"].as_array().unwrap().clone();
        listed
            .iter()
            .any(|tool| tool["name"] == TOOL_ALLOWED_COMMAND)
    };
    let call = |arguments: Value| {
        let params = json!({ "name": TOOL_ALLOWED_COMMAND, "arguments": arguments });
        send("tools/call", params)["result"].clone()
    };
    assert!(offered(), "the tools never change");
    let now = SystemTime::now();
    store
        .allow(&project.who.root, "typos docs", tmp.path(), now)
        .unwrap();
    assert_eq!(call(json!({}))["content"][0]["text"], "typos docs");
    let ran = call(json!({ "command": "typos docs" }));
    assert_eq!(
        ran["content"][0]["text"],
        "fine\ntypos exited with status 0\nfull output: output_read out-1"
    );
    assert_eq!(ran["_meta"][EXIT_CODE_META], 0);
    assert_eq!(call(json!({ "command": "typos" }))["isError"], true);
}
