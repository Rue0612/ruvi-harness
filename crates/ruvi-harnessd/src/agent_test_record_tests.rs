//! Tests for what the memory learns from an agent's test runs.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use collective::memory::events::{EventKind, replay};
use collective::memory::store::Memory;
use ruvi_harness_sandbox::ExecutionMode;
use serde_json::json;

use super::*;
use crate::agent_shell_cargo::{ShellCargo, TurnMode};
use crate::agent_test_note::AgentWork;
use crate::agent_test_note::tests::work;
use crate::config_memory::MemoryConfig;
use crate::project_memory::ProjectMemories;

const PASSED: &str = "test a ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
const FAILED: &str = "test a ... FAILED\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
const NONE_RAN: &str = "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s\n";
const HEADS: [&str; 2] = [
    "1111111111111111111111111111111111111111",
    "2222222222222222222222222222222222222222",
];

/// Answers as `git status` in a clean worktree at the head it is given.
#[derive(Debug)]
struct Head(Arc<Mutex<&'static str>>);

impl CommandConsole for Head {
    fn run(&self, _args: &[String]) -> Result<ConsoleRun, String> {
        let head = self.0.lock().unwrap();
        Ok(ran(0, &format!("# branch.oid {head}\0")))
    }
}

/// Answers as `cargo`, and may move the head while it runs.
#[derive(Debug)]
struct Cargo {
    answer: Arc<Mutex<ConsoleRun>>,
    head: Arc<Mutex<&'static str>>,
    moves_to: Arc<Mutex<Option<&'static str>>>,
}

impl CommandConsole for Cargo {
    fn run(&self, _args: &[String]) -> Result<ConsoleRun, String> {
        if let Some(head) = self.moves_to.lock().unwrap().take() {
            *self.head.lock().unwrap() = head;
        }
        Ok(self.answer.lock().unwrap().clone())
    }
}

fn ran(code: i32, stdout: &str) -> ConsoleRun {
    ConsoleRun {
        exit_code: Some(code),
        stdout: stdout.to_owned(),
        ..ConsoleRun::default()
    }
}

/// A small change in one accepted file.
#[derive(Debug)]
struct Change;

impl WorkSource for Change {
    fn work(&self) -> Result<AgentWork, String> {
        let code: &[(&str, &[&str])] = &[("src/spend.rs", &["add"]), ("tests/life.rs", &["a"])];
        Ok(work(code, &["src/spend.rs"]))
    }
}

struct Fixture {
    memory: Arc<ProjectMemory>,
    tmp: tempfile::TempDir,
    cargo: ShellCargo,
    answer: Arc<Mutex<ConsoleRun>>,
    head: Arc<Mutex<&'static str>>,
    moves_to: Arc<Mutex<Option<&'static str>>>,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("project");
        let init = Command::new("git").args(["init", "-q"]).arg(&root).status();
        assert!(init.unwrap().success());
        let memory = ProjectMemories::new(&tmp.path().join("data"))
            .of(&root, &MemoryConfig::default())
            .unwrap();
        let answer = Arc::new(Mutex::new(ran(0, PASSED)));
        let head = Arc::new(Mutex::new(HEADS[0]));
        let moves_to = Arc::default();
        let mode = Arc::new(TurnMode::default());
        mode.set(ExecutionMode::Build);
        let console = Cargo {
            answer: Arc::clone(&answer),
            head: Arc::clone(&head),
            moves_to: Arc::clone(&moves_to),
        };
        let git = Head(Arc::clone(&head));
        let git = ShellGit::new(Box::new(git), root.clone(), mode.clone());
        let hasher: Arc<dyn CommandConsole> = Arc::new(Head(Arc::clone(&head)));
        let record = TestRecord::new(
            Arc::clone(&memory),
            &Arc::new(git),
            &hasher,
            Box::new(Change),
        );
        let cargo = ShellCargo::new(Box::new(console), root, mode).with_test_record(Some(record));
        Self {
            memory,
            tmp,
            cargo,
            answer,
            head,
            moves_to,
        }
    }

    fn cargo(&self, args: &[&str]) {
        self.cargo.execute(&json!({ "args": args })).unwrap();
    }

    fn answers(&self, run: ConsoleRun) {
        *self.answer.lock().unwrap() = run;
    }

    /// Key, passed and files of each observation, in order.
    fn seen(&self) -> Vec<(String, bool, String)> {
        let events = replay(&memory_dir(self.tmp.path())).unwrap();
        let seen = events.into_iter().map(|event| match event.kind {
            EventKind::Observation {
                key, pass, tree, ..
            } => Some((key, pass, tree)),
            _ => None,
        });
        seen.flatten().collect()
    }
}

fn memory_dir(tmp: &Path) -> PathBuf {
    let mut repos = std::fs::read_dir(tmp.join("data/repos")).unwrap();
    repos.next().unwrap().unwrap().path().join("memory")
}

#[test]
fn each_test_run_is_an_observation_of_its_command_and_files() {
    let fx = Fixture::new();
    fx.cargo(&["test"]);
    fx.answers(ran(101, FAILED));
    fx.cargo(&["test"]);
    *fx.head.lock().unwrap() = HEADS[1];
    fx.cargo(&["test", "-p", "one"]);
    let seen = fx.seen();
    let passed: Vec<bool> = seen.iter().map(|(_, pass, _)| *pass).collect();
    assert_eq!(passed, [true, false, false]);
    assert_eq!(seen[0].0, seen[1].0, "the same command");
    assert_ne!(seen[1].0, seen[2].0, "another command");
    assert_eq!(seen[0].2, seen[1].2, "the same files");
    assert_ne!(seen[1].2, seen[2].2, "other files");
}

#[test]
fn a_run_that_says_nothing_about_the_files_is_left_out() {
    let fx = Fixture::new();
    fx.cargo(&["check"]);
    for run in [
        ran(101, "error: could not compile `one`"),
        ran(0, NONE_RAN),
        ConsoleRun {
            timed_out: true,
            ..ran(0, PASSED)
        },
        ConsoleRun {
            exit_code: None,
            ..ran(0, PASSED)
        },
    ] {
        fx.answers(run);
        fx.cargo(&["test"]);
    }
    assert_eq!(fx.seen(), []);
}

#[test]
fn files_that_change_while_the_tests_run_are_not_what_was_tested() {
    let fx = Fixture::new();
    *fx.moves_to.lock().unwrap() = Some(HEADS[1]);
    fx.cargo(&["test"]);
    assert_eq!(fx.seen(), []);
}

#[test]
fn the_log_never_holds_what_was_typed() {
    let fx = Fixture::new();
    fx.cargo(&["test", "a_private_name"]);
    assert_eq!(fx.seen().len(), 1);
    let events = std::fs::read_dir(memory_dir(fx.tmp.path()).join("events")).unwrap();
    for file in events {
        let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
        assert!(!text.contains("a_private_name"), "{text}");
    }
}

#[test]
fn a_test_that_breaks_after_passing_becomes_one_promoted_note() {
    let fx = Fixture::new();
    fx.answers(ran(101, FAILED));
    fx.cargo(&["test"]);
    let notes = |fx: &Fixture| {
        let read = |memory: &mut Memory| Ok(memory.notes().cloned().collect::<Vec<StoredNote>>());
        fx.memory.with(read).unwrap()
    };
    assert_eq!(notes(&fx), [], "a first failure is no surprise");
    fx.answers(ran(0, PASSED));
    for _ in 0..20 {
        fx.cargo(&["test"]);
    }
    fx.answers(ran(101, FAILED));
    for _ in 0..3 {
        fx.cargo(&["test"]);
    }
    let notes = notes(&fx);
    assert_eq!(notes.len(), 1);
    let title = "`a` in `tests/life.rs` failed with a change in `src/spend.rs`";
    assert_eq!(notes[0].frontmatter.title, title);
    assert!(notes[0].status.promoted);
}
