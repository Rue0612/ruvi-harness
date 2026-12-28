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
