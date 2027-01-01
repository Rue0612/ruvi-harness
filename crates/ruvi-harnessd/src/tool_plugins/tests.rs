//! Tests for an agent's added tools, with a shell script in the place of a
//! tool's program and no sandbox.

use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::json;

use super::*;
use crate::agent_mcp_service::{AGENT_TOOLS, AgentCapsuleTools, AgentToolService, McpCaller};
use crate::config_tools::InstalledTool;
use collective::mcp::McpHandler;
use collective::store::CollectiveStore;

const LONG: Duration = Duration::from_secs(600);
/// Answers each call with how many it had, and ends at one that says `die`.
const COUNTS: &str = r#"
n=0
while read -r line; do
  case "$line" in *die*) exit;; esac
  n=$((n + 1))
  echo '{"method":"notifications/message"}'
  echo "{\"id\":$n,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"call $n\"}]}}"
done"#;

#[derive(Debug)]
struct Script(&'static str, Arc<Mutex<usize>>);

impl ToolRunner for Script {
    fn open(&self, tool: &InstalledTool, stop: RunStop) -> Result<LongRun, String> {
        *self.1.lock().unwrap() += 1;
        let mut program = Command::new("sh");
        program.args(["-c", self.0]);
        let ends = (Instant::now() + tool.idle, &[stop][..]);
        LongRun::start(&mut program, ends, ()).map_err(|err| err.to_string())
    }

    /// `none` is the input that can't be drawn, and `plain` has no look.
    fn draw(&self, _: &InstalledTool, input: &str, _: &RunStop) -> Result<Picture, String> {
        if input == "none" {
            return Err("no display".to_owned());
        }
        Ok(Picture {
            png: input.to_owned(),
            has_look: input != "plain",
        })
    }
}

struct Fixture {
    tools: ToolPlugins,
    mode: Arc<TurnMode>,
    starts: Arc<Mutex<usize>>,
}

fn fixture(script: &'static str, idle: Duration) -> Fixture {
    let tool = InstalledTool {
        name: "probe".to_owned(),
        definition: json!({ "name": "probe" }),
        program: "/nothing".into(),
        rights: Vec::new(),
        idle,
    };
    let (mode, starts) = (Arc::new(TurnMode::default()), Arc::default());
    let runner = Box::new(Script(script, Arc::clone(&starts)));
    let tools = ToolPlugins::new(vec![tool], runner, Arc::clone(&mode));
    Fixture {
        tools,
        mode,
        starts,
    }
}

impl Fixture {
    fn call(&self, text: &str) -> Result<String, String> {
        let answer = self.tools.call("probe", &json!({ "text": text })).unwrap();
        answer.map(|answer| answer.text)
    }

    fn starts(&self) -> usize {
        *self.starts.lock().unwrap()
    }
}

#[test]
fn a_program_stays_open_between_calls_and_ends_with_the_turn() {
    let fx = fixture(COUNTS, LONG);
    assert!(fx.tools.call("other", &json!({})).is_none());
    {
        let _turn = fx.mode.for_turn(ExecutionMode::Build);
        assert_eq!(fx.starts(), 0);
        assert_eq!(fx.call("").unwrap(), "call 1");
        assert_eq!(fx.call("").unwrap(), "call 2");
    }
    assert!(fx.call("").unwrap_err().contains("Plan mode"));
    let _turn = fx.mode.for_turn(ExecutionMode::Build);
    assert_eq!(fx.call("").unwrap(), "call 1");
    assert_eq!(fx.starts(), 2);
}

#[test]
fn plan_mode_shows_the_tool_and_refuses_it() {
    let fx = fixture(COUNTS, LONG);
    let _turn = fx.mode.for_turn(ExecutionMode::Plan);
    assert_eq!(fx.tools.definitions().count(), 1);
    assert!(fx.call("").unwrap_err().contains("Plan mode"));
    assert_eq!(fx.starts(), 0);
}

#[test]
fn a_program_that_is_not_used_is_closed() {
    let fx = fixture(COUNTS, Duration::from_millis(100));
    let _turn = fx.mode.for_turn(ExecutionMode::Build);
    assert_eq!(fx.call("").unwrap(), "call 1");
    let session = fx.tools.open.lock().unwrap()["probe"].clone();
    let started = Instant::now();
    while !session.is_ended() {
        assert!(started.elapsed() < LONG);
        std::thread::yield_now();
    }
    assert_eq!(fx.call("").unwrap(), "call 1");
    assert_eq!(fx.starts(), 2);
}

/// Whatever it says after that would pass for the answer to another call.
#[test]
fn a_program_that_fails_to_answer_is_ended() {
    let scripts = [
        COUNTS,
        "read -r line; echo no json; sleep 600",
        "read -r line; head -c 3000000 /dev/zero | tr '\\0' x; sleep 600",
    ];
    for script in scripts {
        let fx = fixture(script, LONG);
        let _turn = fx.mode.for_turn(ExecutionMode::Build);
        let err = fx.call("die").unwrap_err();
        assert!(err.contains("starts it again"), "{err}");
        let _ = fx.call("die");
        assert_eq!(fx.starts(), 2, "{script}");
    }
}

#[test]
fn a_call_ends_at_its_limit_or_with_the_turn() {
    // One that doesn't read, and gets more than its pipe holds.
    let silent = fixture("exec sleep 600", LONG);
    let turn = silent.mode.for_turn(ExecutionMode::Build);
    let (_, ends) = silent.mode.turn();
    let session = silent.tools.session(&silent.tools.tools[0], ends).unwrap();
    let much = json!("x".repeat(1024 * 1024));
    let limit = Duration::from_millis(100);
    let err = session.call("probe", &much, limit, LONG).unwrap_err();
    assert!(err.contains("it took more than"), "{err}");

    std::thread::scope(|scope| {
        let (_, ends) = silent.mode.turn();
        let session = silent.tools.session(&silent.tools.tools[0], ends).unwrap();
        let waits = scope.spawn(move || session.call("probe", &json!({}), LONG, LONG));
        drop(turn);
        waits.join().unwrap().unwrap_err();
    });
}

/// The agent gets it after the harness's own tools, and its images with its
/// text.
#[test]
fn an_agent_gets_it_with_the_other_tools() {
    const SHOWS: &str = r#"read -r line
        echo '{"id":1,"result":{"isError":true,"content":[{"type":"text","text":"seen"},
        {"type":"image","mimeType":"image/png","data":"iVBORw0KGgo="}]}}' | tr -d '\n'
        echo; sleep 600"#;
    let tmp = tempfile::tempdir().unwrap();
    let collective = CollectiveStore::new(tmp.path());
    let Fixture { tools, mode, .. } = fixture(SHOWS, LONG);
    let service = AgentCapsuleTools::new(McpHandler::new(collective)).with_plugins(tools);
    let _turn = mode.for_turn(ExecutionMode::Build);
    let ask = |method: &str, params: Value| {
        let message = json!({ "jsonrpc": "2.0", "id": 5, "method": method, "params": params });
        service.handle(&McpCaller::new("a"), &message).unwrap()
    };
    let list = ask("tools/list", json!({}));
    let names = list["result"]["tools"].as_array().unwrap().iter();
    let names: Vec<_> = names.map(|tool| tool["name"].as_str().unwrap()).collect();
    assert_eq!(names.last(), Some(&"probe"));
    assert!(
        names[..names.len() - 1]
            .iter()
            .all(|name| AGENT_TOOLS.contains(name))
    );

    let result = &ask("tools/call", json!({ "name": "probe" }))["result"];
    assert_eq!(result["isError"], true);
    assert_eq!(result["content"][0]["text"], "seen");
    assert_eq!(result["content"][1]["data"], "iVBORw0KGgo=");
    let other = ask("tools/call", json!({ "name": "other" }));
    assert_eq!(other["error"]["message"], "unknown tool `other`");
}

#[test]
fn a_picture_is_drawn_only_for_a_tool_that_may() {
    const DRAWS: &str = r#"n=0
        while read -r line; do
          n=$((n + 1)); text=${line#*\"text\":\"}; text=${text%%\"*}
          echo "{\"id\":$n,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"seen\"},
            {\"type\":\"resource\",\"resource\":{\"uri\":\"ruvi-harness:picture\",\"text\":\"$text\"}}]}}" | tr -d '\n'
          echo
        done"#;
    let mut fx = fixture(DRAWS, LONG);
    let _turn = fx.mode.for_turn(ExecutionMode::Build);
    let call = |tools: &ToolPlugins, text: &str| {
        let answer = tools.call("probe", &json!({ "text": text }));
        answer.unwrap().unwrap()
    };
    let refused = call(&fx.tools, "one");
    assert!(refused.failed && refused.images.is_empty());
    assert!(refused.text.contains("`picture`"), "{}", refused.text);

    fx.tools.tools[0].rights.push(ToolRight::Picture);
    let drawn = call(&fx.tools, "one");
    assert_eq!((drawn.text.as_str(), drawn.failed), ("seen", false));
    assert_eq!(drawn.images, ["one"]);
    let plain = call(&fx.tools, "plain");
    assert!(plain.text.contains("standard look"), "{}", plain.text);
    let none = call(&fx.tools, "none");
    assert_eq!(none.text, "seen\nNo picture: no display");
    assert!(none.failed && none.images.is_empty());
}
