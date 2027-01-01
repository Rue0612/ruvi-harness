//! An added tool for real in its sandbox (decision `0114`): what stays open
//! between two calls, and what each right gives it.
#![cfg(target_os = "linux")]

mod service;
mod zone_c;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ruvi_harness_sandbox::{DEFAULT_CONSOLE_TIMEOUT, ExecutionMode};
use ruvi_harnessd::agent_shell_cargo::TurnMode;
use ruvi_harnessd::agent_shell_cargo_zone::ZoneCCargo;
use ruvi_harnessd::config_tools::{InstalledTool, ToolRight};
use ruvi_harnessd::tool_plugins::{ToolPlugins, ZoneCTools};
use ruvi_harnessd::worktrees::AgentGit;
use serde_json::json;
use zone_c::{Leases, zone};

const NAME: &str = "zone_tool";
/// A tool that runs the Python it is given, and keeps what that sets. What it
/// has to draw is Python too.
const PROGRAM: &str = r#"#!/usr/bin/env python3
import json, sys
if "--picture" in sys.argv:
    exec(sys.stdin.read())
    print("iVBORw0KGgo=")
    sys.exit()
kept = {}
for line in sys.stdin:
    call = json.loads(line)
    said = []
    asked = []
    kept["draw"] = lambda text: asked.append({"uri": "ruvi-harness:picture", "text": text})
    kept["say"] = lambda text: said.append(str(text))
    try:
        exec(call["params"]["arguments"]["code"], kept)
    except Exception as err:
        said.append("refused: " + type(err).__name__)
    content = [{"type": "text", "text": text} for text in said]
    content += [{"type": "resource", "resource": one} for one in asked]
    print(json.dumps({"id": call["id"], "result": {"content": content}}), flush=True)
"#;
/// Opens a terminal and says what a program in it takes it for.
const TERMINAL: &str = r#"
import os, pty
pid, fd = pty.fork()
if pid == 0:
    os.execvp("sh", ["sh", "-c", "test -t 0 && read -r x && echo got $x"])
"#;
const PRESS: &str = r#"
os.write(fd, b"key\n")
seen = b""
while b"got key" not in seen:
    seen += os.read(fd, 1024)
say("typed")
"#;

struct Fixture {
    tmp: tempfile::TempDir,
    leases: Arc<Leases>,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let fx = Self {
            tmp,
            leases: Arc::default(),
        };
        for dir in ["worktree", "agent/target", "tool/bin"] {
            fs::create_dir_all(fx.path(dir)).unwrap();
        }
        fs::write(fx.path("tool/bin/probe"), PROGRAM).unwrap();
        let mode = fs::Permissions::from_mode(0o755);
        fs::set_permissions(fx.path("tool/bin/probe"), mode).unwrap();
        fx
    }

    fn path(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }

    fn tools(&self, rights: &[ToolRight], mode: &Arc<TurnMode>) -> ToolPlugins {
        let git = AgentGit::new(self.path("git"));
        let zone = zone(
            &self.path("worktree"),
            &git,
            &self.path("agent"),
            &self.leases,
        );
        let cargo = ZoneCCargo {
            zone,
            target_dir: self.path("agent/target"),
            home: Some(self.path("home")),
            timeout: DEFAULT_CONSOLE_TIMEOUT,
            incremental: false,
        };
        let tool = InstalledTool {
            name: "probe".to_owned(),
            definition: json!({}),
            program: self.path("tool/bin/probe"),
            rights: rights.to_vec(),
            idle: Duration::from_secs(60),
        };
        ToolPlugins::new(vec![tool], Box::new(ZoneCTools(cargo)), Arc::clone(mode))
    }

    /// How many temporary directories of commands are there.
    fn scratch(&self) -> usize {
        fs::read_dir(self.path("agent/console")).map_or(0, Iterator::count)
    }
}

fn run(tools: &ToolPlugins, code: &str) -> String {
    let answer = tools.call("probe", &json!({ "code": code }));
    answer.unwrap().unwrap().text
}

/// One right after the other, on a program that waits in between.
#[test]
fn a_terminal_stays_open_between_calls_and_goes_with_the_turn() {
    if !service::is_there(NAME) {
        return;
    }
    let fx = Fixture::new();
    let mode = Arc::new(TurnMode::default());
    let tools = fx.tools(&[ToolRight::Terminal, ToolRight::RunProject], &mode);
    let turn = mode.for_turn(ExecutionMode::Build);
    assert_eq!(run(&tools, TERMINAL), "");
    assert_eq!(run(&tools, PRESS), "typed");
    assert_eq!(*fx.leases.0.lock().unwrap(), ["acquire probe-task"]);
    assert_eq!(fx.scratch(), 1);
    drop(turn);
    drop(tools);
    let leases = fx.leases.0.lock().unwrap().clone();
    assert_eq!(leases, ["acquire probe-task", "release 1"]);
    assert_eq!(fx.scratch(), 0);
}

#[test]
fn it_has_only_the_rights_it_was_given() {
    if !service::is_there(NAME) {
        return;
    }
    let run_built = "import os, shutil, subprocess\n\
        shutil.copy('/bin/true', os.environ['CARGO_TARGET_DIR'] + '/p')\n\
        subprocess.run([os.environ['CARGO_TARGET_DIR'] + '/p'], check=True); say('ran')";
    let cases = [
        (ToolRight::Terminal, TERMINAL, run_built),
        (ToolRight::RunProject, run_built, TERMINAL),
    ];
    for (right, may, may_not) in cases {
        let fx = Fixture::new();
        let mode = Arc::new(TurnMode::default());
        let tools = fx.tools(&[right], &mode);
        let _turn = mode.for_turn(ExecutionMode::Build);
        assert!(!run(&tools, may).contains("refused"), "{right:?}");
        assert!(run(&tools, may_not).contains("refused"), "{right:?}");
    }
}

/// It changes the agent's copy of the project, and nothing else: not its own
/// program, what a repository could run later, or what is outside.
#[test]
fn it_changes_only_the_worktree() {
    if !service::is_there(NAME) {
        return;
    }
    let fx = Fixture::new();
    let mode = Arc::new(TurnMode::default());
    let tools = fx.tools(&[ToolRight::Terminal, ToolRight::RunProject], &mode);
    let _turn = mode.for_turn(ExecutionMode::Build);
    assert_eq!(run(&tools, "open('made', 'w').write('x')"), "");
    assert_eq!(fs::read_to_string(fx.path("worktree/made")).unwrap(), "x");
    let program = fx.path("tool/bin/probe");
    let outside = fx.path("outside");
    for path in [program, outside.clone(), fx.path("worktree/.git")] {
        let code = format!("open({:?}, 'w').write('x')", path.to_str().unwrap());
        assert!(run(&tools, &code).contains("refused"), "{}", path.display());
    }
    fs::write(&outside, "secret").unwrap();
    let code = format!("say(open({:?}).read())", outside.to_str().unwrap());
    assert!(run(&tools, &code).contains("refused"));
    let connect = "import socket; socket.create_connection(('1.1.1.1', 53), 2)";
    assert!(run(&tools, connect).contains("refused"));
    assert_eq!(
        fs::read_to_string(fx.path("tool/bin/probe")).unwrap(),
        PROGRAM
    );
}

/// Where a tool draws there is the look of the user's terminal, and no
/// project. Where it runs it is the other way around.
#[test]
fn it_draws_with_the_users_look_and_without_the_project() {
    if !service::is_there(NAME) {
        return;
    }
    let fx = Fixture::new();
    let look = fx.path("home/.config/alacritty/alacritty.toml");
    let (key, code) = (fx.path("home/.ssh/key"), fx.path("worktree/code"));
    let built = fx.path("agent/target/built");
    for file in [&look, &key, &code, &built] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "x").unwrap();
    }
    let mode = Arc::new(TurnMode::default());
    let tools = fx.tools(&[ToolRight::Picture], &mode);
    let _turn = mode.for_turn(ExecutionMode::Build);
    assert!(run(&tools, &format!("open({look:?})")).contains("refused"));

    let paint = format!(
        "import os, pty, socket\n\
         open({look:?}).read(); pty.openpty()\n\
         assert os.environ['HOME'] == {home:?}\n\
         os.mkdir('/tmp/.X11-unix'); socket.socket(socket.AF_UNIX).bind('/tmp/.X11-unix/X0')\n\
         for path, how in [({key:?}, 'r'), ({code:?}, 'r'), ({built:?}, 'r'), ({look:?}, 'w')]:\n\
         \x20   try: open(path, how)\n\
         \x20   except OSError: continue\n\
         \x20   sys.exit('opened ' + path)\n\
         try: socket.create_connection(('1.1.1.1', 53), 2)\n\
         except OSError: pass\n\
         else: sys.exit('has a network')\n",
        home = fx.path("home"),
    );
    let draw = |paint: &str| {
        let answer = tools.call("probe", &json!({ "code": format!("draw({paint:?})") }));
        answer.unwrap().unwrap()
    };
    let drawn = draw(&paint);
    assert_eq!(drawn.text, "");
    assert_eq!(drawn.images, ["iVBORw0KGgo="]);
    let failed = draw("sys.exit('no display')");
    assert_eq!(failed.text, "\nNo picture: no display");
    assert_eq!(fx.scratch(), 1, "only the open tool's");
}
