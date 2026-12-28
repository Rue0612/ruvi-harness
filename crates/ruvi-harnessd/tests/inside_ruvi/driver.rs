//! The stand-in driver: at any prompt it edits a file with its own hands and
//! asks the harness to run a command.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

use ruvi_harness_sandbox::{MCP_SOCKET_NAME, ZONE_A_MCP_DIR};
use ruvi_harnessd::agent_shell_cargo::TOOL_SHELL_CARGO;
use serde_json::{Value, json};

/// Environment variable that turns the test binary into the driver.
pub const ROLE_ENV: &str = "RUVI_INSIDE_TEST_DRIVER";
pub const EDITED_FILE: &str = "README.md";
pub const EDITED_TEXT: &str = "edited by the agent\n";
/// What the stand-in `cargo` writes, and where.
pub const COMMAND_FILE: &str = "from-command.txt";
pub const COMMAND_TEXT: &str = "written by a command\n";

pub fn run() {
    for line in std::io::stdin().lines().map_while(Result::ok) {
        let message: Value = serde_json::from_str(&line).unwrap();
        let result = match message["method"].as_str().unwrap_or_default() {
            "driver/initialize" => json!({ "protocolVersion": 1 }),
            "driver/session_open" => json!({ "sessionId": "s-1" }),
            "driver/prompt" => {
                work();
                json!({ "stopReason": "end_turn" })
            }
            _ => continue,
        };
        let answer = json!({ "jsonrpc": "2.0", "id": message["id"], "result": result });
        println!("{answer}");
    }
}

fn work() {
    std::fs::write(EDITED_FILE, EDITED_TEXT).unwrap();
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": TOOL_SHELL_CARGO, "arguments": { "args": ["check"] } } });
    let mut harness = UnixStream::connect(Path::new(ZONE_A_MCP_DIR).join(MCP_SOCKET_NAME)).unwrap();
    writeln!(harness, "{request}").unwrap();
    let mut answer = String::new();
    BufReader::new(harness).read_line(&mut answer).unwrap();
}
