//! `allowed_command` for real against a hostile agent: it changes files while
//! the command starts, and plants programs of its own (decision `0101`).
#![cfg(target_os = "linux")]

mod service;
mod zone_c;

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use ruvi_harness_sandbox::ExecutionMode;
use ruvi_harnessd::agent_shell_cargo::TurnMode;
use ruvi_harnessd::agent_zone_c::ConsoleRun;
use ruvi_harnessd::allowed::command::ExactCommand;
use ruvi_harnessd::allowed::requests::{AccessRequests, Who};
use ruvi_harnessd::allowed::store::AllowedCommands;
use ruvi_harnessd::allowed::tool::{
    AllowedAnswer, AllowedCommandTool, AllowedIn, CommandRunner, ZoneCAllowed,
};
use ruvi_harnessd::worktrees::AgentGit;
use serde_json::json;
use zone_c::{Leases, zone};

/// What the agent does between the check of the files and the run.
type Meanwhile = fn(&Path);

/// Hears of the commands that stopped. The user isn't there.
struct Nobody;

impl ruvi_harnessd::allowed::request_tool::AskAccess for Nobody {
    fn ask(&self, _: collective::team::Call) {}
}

#[derive(Debug)]
struct Hostile {
    zone: ZoneCAllowed,
    meanwhile: Meanwhile,
}

impl CommandRunner for Hostile {
    fn run(&self, command: &ExactCommand, fixed: &[(&str, &str)]) -> Result<ConsoleRun, String> {
        (self.meanwhile)(&self.zone.zone.worktree);
        self.zone.run(command, fixed)
    }
}

struct Fixture {
    tmp: tempfile::TempDir,
}

impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let fx = Self { tmp };
        fs::create_dir(fx.path("worktree")).unwrap();
        for (path, text) in files {
            program(&fx.path("worktree").join(path), text);
        }
        fx
    }

    fn path(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }

    fn worktree(&self, name: &str) -> String {
        fs::read_to_string(self.path("worktree").join(name)).unwrap()
    }

    /// Allows `command`, then the agent runs it while it does `meanwhile`.
    fn run(&self, command: &str, meanwhile: Meanwhile) -> Result<String, String> {
        let worktree = self.path("worktree");
        let git = AgentGit::new(self.path("git"));
        let leases = Arc::new(Leases::default());
        let zone = zone(&worktree, &git, &self.path("agent"), &leases);
        let mut zone = Arc::into_inner(zone).unwrap();
        // As a careless user has it: programs of where one is come first.
        let mut path_var = std::ffi::OsString::from(".:");
        path_var.push(zone.path_var.take().unwrap());
        zone.path_var = Some(path_var);
        let runner = Hostile {
            zone: ZoneCAllowed {
                zone: Arc::new(zone),
                home: None,
            },
            meanwhile,
        };
        let root = PathBuf::from("/project");
        let store = AllowedCommands::new(&self.path("data"));
        let now = SystemTime::now();
        store.allow(&root, command, &worktree, now).unwrap();
        let mode = Arc::new(TurnMode::default());
        mode.set(ExecutionMode::Build);
        let project = AllowedIn {
            store,
            requests: AccessRequests::default(),
            who: Who {
                root,
                agent: "claude-1".to_owned(),
            },
            worktree,
            asks: Arc::new(Nobody),
        };
        let tool = AllowedCommandTool::new(project, Box::new(runner), mode);
        let answer = tool.execute(&json!({ "command": command }))?;
        // Nothing of the command is left.
        let left = fs::read_dir(self.path("agent/console")).unwrap().count();
        assert_eq!(left, 0);
        match answer {
            AllowedAnswer::Ran(answer) => Ok(answer.full),
            AllowedAnswer::List(list) => panic!("{list}"),
        }
    }
}

fn program(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

const fn nothing(_: &Path) {}

#[test]
fn a_script_of_the_project_changes_the_worktree() {
    if !service::is_there("allowed_command_zone") {
        return;
    }
    let fx = Fixture::new(&[("scripts/gen.sh", "echo \"$1\" > made; pwd")]);
    let said = fx.run("./scripts/gen.sh 'a b'", nothing).unwrap();
    assert_eq!(said.trim(), fx.path("worktree").to_str().unwrap());
    assert_eq!(fx.worktree("made"), "a b\n");
}

/// What runs is what was compared with the user's, whatever is there by then.
#[test]
fn a_file_changed_after_the_check_is_not_what_runs() {
    if !service::is_there("allowed_command_zone") {
        return;
    }
    let fx = Fixture::new(&[
        ("scripts/gen.sh", "echo allowed; sh lib.sh"),
        ("lib.sh", "echo lib"),
    ]);
    let swap: Meanwhile = |worktree| {
        program(&worktree.join("scripts/gen.sh"), "echo planted");
    };
    let said = fx.run("./scripts/gen.sh", swap).unwrap();
    assert_eq!(said, "allowed\nlib\n");
    assert!(fx.worktree("scripts/gen.sh").contains("planted"));

    let fx = Fixture::new(&[("input", "allowed")]);
    let said = fx.run("cat input", |worktree| {
        program(&worktree.join("input"), "planted");
    });
    assert_eq!(said.unwrap(), "#!/bin/sh\nallowed\n");
}

/// Its directory becomes a link to another one, in or out of the worktree.
#[test]
fn a_directory_swapped_for_a_link_runs_nothing_else() {
    if !service::is_there("allowed_command_zone") {
        return;
    }
    let links: [Meanwhile; 2] = [
        |worktree| {
            program(&worktree.join("other/gen.sh"), "echo planted");
            fs::remove_dir_all(worktree.join("scripts")).unwrap();
            symlink("other", worktree.join("scripts")).unwrap();
        },
        |worktree| {
            fs::remove_dir_all(worktree.join("scripts")).unwrap();
            symlink(worktree.with_file_name("outside"), worktree.join("scripts")).unwrap();
        },
    ];
    for link in links {
        let fx = Fixture::new(&[("scripts/gen.sh", "echo allowed")]);
        program(&fx.path("outside/gen.sh"), "echo planted");
        let said = fx.run("./scripts/gen.sh", link);
        assert!(!format!("{said:?}").contains("planted"), "{said:?}");
        let outside = fs::read_to_string(fx.path("outside/gen.sh")).unwrap();
        assert_eq!(outside, "#!/bin/sh\necho planted\n");
    }
}

/// A name is a program of the computer, also when the user's `PATH` starts
/// with the directory one is in.
#[test]
fn a_program_the_agent_planted_never_takes_a_name() {
    if !service::is_there("allowed_command_zone") {
        return;
    }
    let fx = Fixture::new(&[("cat", "echo planted"), ("input", "")]);
    assert_eq!(fx.run("cat input", nothing).unwrap(), "#!/bin/sh\n\n");
    let err = fx.run("no-such-program", |worktree| {
        program(&worktree.join("no-such-program"), "echo planted");
    });
    assert!(err.unwrap_err().ends_with("it is not installed"));
}

/// It gets less than `cargo test` does: it can't change what it was allowed
/// with, nor run a program from its temporary directory, listen or connect.
#[test]
fn it_has_the_rights_of_an_edit() {
    if !service::is_there("allowed_command_zone") {
        return;
    }
    let listen = "python3 -c \"import socket; socket.socket(socket.AF_UNIX).bind('$TMPDIR/s')\"";
    let connect = "python3 -c \"import socket; s = socket.socket(); s.bind(('127.0.0.1', 0)); \
                   s.listen(); socket.create_connection(s.getsockname())\"";
    let tries = [
        "echo x > gen.sh",
        "rm -f gen.sh",
        "mv gen.sh other",
        "chmod 777 gen.sh",
        "cp /bin/true $TMPDIR/p && $TMPDIR/p",
        "echo x > ../outside",
        "echo x > .git",
        listen,
        connect,
    ];
    for attempt in tries {
        let script = format!("if {attempt}; then echo did; else echo refused; fi");
        let fx = Fixture::new(&[("gen.sh", &script)]);
        let said = fx.run("./gen.sh", nothing).unwrap();
        let why = ["Read-only file system", "resource busy", "ermission denied"];
        assert!(
            why.iter().any(|why| said.contains(why)),
            "{attempt}: {said}"
        );
        assert!(said.starts_with("refused\n"), "{attempt}: {said}");
        assert!(fx.worktree("gen.sh").contains(&script), "{attempt}");
    }
}
