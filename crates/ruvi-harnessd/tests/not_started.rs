//! A sandbox that didn't start says nothing about the command: it is an error,
//! never an exit code that somebody reads as an answer.
#![cfg(target_os = "linux")]

mod service;
mod zone_c;

use std::sync::Arc;

use ruvi_harness_sandbox::DEFAULT_CONSOLE_TIMEOUT;
use ruvi_harnessd::agent_file_search::FileSearch;
use ruvi_harnessd::agent_shell_cargo_zone::ZoneCCargo;
use ruvi_harnessd::agent_zone_c::{CommandConsole, ZoneCCommand};
use ruvi_harnessd::git_reader::{GitReader, GitReaderSpec};
use ruvi_harnessd::worktrees::AgentGit;
use serde_json::json;
use zone_c::{Leases, zone};

/// A zone where no program can start: none is on its `PATH`.
fn zone_without_a_start(tmp: &tempfile::TempDir) -> Arc<ZoneCCommand> {
    let [worktree, empty] = ["worktree", "empty"].map(|name| tmp.path().join(name));
    for dir in [&worktree, &empty] {
        std::fs::create_dir(dir).unwrap();
    }
    let git = AgentGit::new(tmp.path().join("git"));
    let leases = Arc::new(Leases::default());
    let mut zone = zone(&worktree, &git, &tmp.path().join("agent"), &leases);
    Arc::get_mut(&mut zone).unwrap().path_var = Some(empty.into());
    zone
}

/// Git says with 1 that it found nothing.
#[test]
fn a_search_that_did_not_start_is_not_an_empty_one() {
    if !service::is_there("not_started") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let search = FileSearch::in_zone(&zone_without_a_start(&tmp));
    let found = search.search_text(&json!({ "text": "x" }));
    let error = found.expect_err("nothing was searched");
    assert!(error.contains("did not start"), "{error}");
}

/// Any other code than 0 says that the tests caught a mutant.
#[test]
fn tests_that_did_not_start_did_not_fail() {
    if !service::is_there("not_started") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let cargo = ZoneCCargo {
        zone: zone_without_a_start(&tmp),
        target_dir: tmp.path().join("target"),
        home: None,
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        incremental: false,
    };
    let error = cargo.run(&["test".to_owned()]).expect_err("nothing ran");
    assert!(error.contains("did not start"), "{error}");
}

/// The reason is all that tells a broken sandbox from a broken repository.
#[test]
fn a_git_that_did_not_start_says_why() {
    if !service::is_there("not_started") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let objects = tmp.path().join("objects");
    std::fs::create_dir(&objects).unwrap();
    let own_program = env!("CARGO_BIN_EXE_ruvi-harnessd").into();
    let mut spec = GitReaderSpec::new(own_program, tmp.path().join("shims"), objects).unwrap();
    spec.git = "/usr/bin/no-such-git".into();
    let error = GitReader::open(spec).err().expect("nothing ran");
    let error = error.to_string();
    assert!(error.contains("did not start"), "{error}");
    assert!(error.contains("no-such-git"), "{error}");
}
