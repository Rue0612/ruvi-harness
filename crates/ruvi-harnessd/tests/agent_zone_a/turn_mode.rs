//! The mode a turn's tools see belongs to that turn alone: a prompt queued
//! behind it cannot change it, and once any turn ends (normally, cancelled
//! or failed) the agent's tools are back in Plan mode until the next turn
//! starts.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use ruvi_harnessd::agent_shell_cargo::DENY_BROKER;
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::{CANCEL_DELAY, FAIL_PROMPT, Fixture, STALL_LIMIT, WAIT_PROMPT, call, start_agent};

/// Prompt that makes the fake driver wait for `driver/cancel`, then report
/// the mode its tools see before the turn ends.
pub const PROBE_PROMPT: &str = "wait, then probe the mode";
/// File in the worktree where the fake driver writes the mode its tools
/// see when it is cancelled between turns.
pub const IDLE_PROBE_FILE: &str = ".mode-probe";
/// What a probe reports when the tools refused a Plan-mode command.
pub const PROBE_PLAN: &str = "plan";
/// What a probe reports when the tools ran it.
pub const PROBE_BUILD: &str = "build";
/// How often the test looks for the between-turns probe file.
const POLL: std::time::Duration = std::time::Duration::from_millis(50);

/// The mode the agent's tools apply now: `cargo check` is refused in Plan
/// mode and runs (and fails, with no `Cargo.toml`) in Build mode.
pub fn probe_mode() -> &'static str {
    Command::new("cargo")
        .arg("check")
        .output()
        .map_or(PROBE_BUILD, |out| {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            if text.contains(DENY_BROKER) {
                PROBE_PLAN
            } else {
                PROBE_BUILD
            }
        })
}

pub fn a_queued_prompt_does_not_change_the_running_turns_mode(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let id = start_agent(&sup, fx);
    let worktree = worktree_of(&sup, &id);
    let prompt = |prompt: &'static str, mode: Option<&str>| {
        let (sup, repo, id) = (sup.clone(), fx.repo.clone(), id.clone());
        let mut params = json!({ "repoPath": repo, "id": id, "prompt": prompt });
        if let Some(mode) = mode {
            params["mode"] = json!(mode);
        }
        std::thread::spawn(move || call(&sup, "agent/prompt", &params))
    };
    let cancel = || {
        call(
            &sup,
            "agent/cancel",
            &json!({ "repoPath": fx.repo, "id": id }),
        )
        .unwrap()
    };

    // A Plan turn runs while a Build prompt waits for it.
    let plan = prompt(PROBE_PROMPT, Some("plan"));
    std::thread::sleep(CANCEL_DELAY);
    let build = prompt(WAIT_PROMPT, None);
    std::thread::sleep(CANCEL_DELAY);
    cancel();
    let plan = plan.join().unwrap().unwrap();
    assert_eq!(
        plan["text"],
        format!("mode={PROBE_PLAN}"),
        "the queued Build prompt changed the running Plan turn: {plan}"
    );

    // The Build turn now runs; once it is cancelled, the tools are Plan.
    std::thread::sleep(CANCEL_DELAY);
    cancel();
    let build = build.join().unwrap().unwrap();
    assert_eq!(build["report"]["stop_reason"], "cancelled", "{build}");
    assert_eq!(
        idle_mode(&worktree, &cancel),
        PROBE_PLAN,
        "after a cancelled turn"
    );

    // A Build turn that fails leaves the tools in Plan too.
    let failed = prompt(FAIL_PROMPT, None).join().unwrap();
    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(
        idle_mode(&worktree, &cancel),
        PROBE_PLAN,
        "after a failed turn"
    );

    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    println!("test a_queued_prompt_does_not_change_the_running_turns_mode ... ok");
}

/// Asks the fake driver, between turns, which mode its tools see.
fn idle_mode(worktree: &Path, cancel: &dyn Fn() -> Value) -> String {
    let file = worktree.join(IDLE_PROBE_FILE);
    let _ = std::fs::remove_file(&file);
    cancel();
    let start = Instant::now();
    loop {
        if let Ok(mode) = std::fs::read_to_string(&file) {
            return mode;
        }
        assert!(start.elapsed() < STALL_LIMIT, "no probe between turns");
        std::thread::sleep(POLL);
    }
}

fn worktree_of(sup: &Supervisor, id: &str) -> PathBuf {
    let list = call(sup, "agent/list", &Value::Null).unwrap();
    let agent = list["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == id)
        .unwrap_or_else(|| panic!("agent {id} in {list}"));
    PathBuf::from(agent["worktree"].as_str().unwrap())
}
