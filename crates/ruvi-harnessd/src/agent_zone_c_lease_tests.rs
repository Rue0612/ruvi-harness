//! Tests for how an agent's command waits for its place, against the places of
//! a real service.

use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::thread;

use ruvi_harness_sandbox::{ExecutionMode, Sandboxes};

use super::*;
use crate::agent_activity::Activity;
use crate::quotas::GlobalQuotas;
use crate::supervisor::Supervisor;
use crate::worktrees::AgentGit;

const TASK: &str = "task";
const BUILD: CommandSetup<'_> = CommandSetup {
    program: "/usr/bin/cargo",
    target_dir: None,
    home: None,
    fixed: &[],
    env: &[],
    timeout: Duration::from_secs(1),
    place: LeaseKind::Command,
};

/// A review's tests go before the agents' builds, and what somebody waits for
/// goes before both.
#[test]
fn only_what_builds_steps_back() {
    let agent = agent().zone.caller;
    let builds = [&Caller::Review, &agent].map(|caller| caller.steps_back(LeaseKind::Command));
    assert_eq!(builds, [Some(REVIEW_NICE), Some(AGENT_NICE)]);
    const { assert!(REVIEW_NICE < AGENT_NICE) };
    for kind in [LeaseKind::Small, LeaseKind::Tool] {
        assert_eq!(agent.steps_back(kind), None);
        assert_eq!(Caller::Review.steps_back(kind), None);
    }
}

struct Agent {
    _tmp: tempfile::TempDir,
    leases: Supervisor,
    mode: Arc<TurnMode>,
    waits: Arc<TurnWaits>,
    activity: Activity,
    zone: ZoneCCommand,
}

/// An agent on a computer with one place for builds and one for tools.
fn agent() -> Agent {
    let tmp = tempfile::tempdir().unwrap();
    let quotas = GlobalQuotas {
        max_global_commands: 1,
        ..GlobalQuotas::default()
    };
    let leases = Supervisor::new(tmp.path().join("data"), quotas);
    let (mode, waits) = (Arc::new(TurnMode::default()), Arc::<TurnWaits>::default());
    let zone = ZoneCCommand {
        sandboxes: Sandboxes::new(PathBuf::from("/nonexistent")),
        leases: Arc::new(leases.clone()),
        task_id: TASK.to_owned(),
        worktree: tmp.path().to_owned(),
        git: AgentGit::new(tmp.path().join("git")),
        console_dir: tmp.path().join("console"),
        canary_env_file: None,
        path_var: None,
        seq: AtomicU64::new(0),
        stop: RunStop::default(),
        caller: Caller::Agent(Arc::clone(&mode), Arc::clone(&waits)),
    };
    Agent {
        _tmp: tmp,
        leases,
        mode,
        activity: Activity::new(Arc::default(), None, Arc::clone(&waits)),
        waits,
        zone,
    }
}

/// Runs a build that finds no place until `end`, which happens once the user
/// sees that it waits.
fn ended_while_it_waits(agent: &Agent, end: impl FnOnce()) -> String {
    let _turn = agent.activity.turn("Fix it");
    thread::scope(|scope| {
        let args = ["test".to_owned(), "-q".to_owned()];
        let run = scope.spawn(move || agent.zone.run(&BUILD, &args));
        while agent.activity.doing().now.as_deref() != Some("in line: cargo test") {
            assert!(!run.is_finished(), "it does not wait");
            thread::sleep(Duration::from_millis(5));
        }
        end();
        run.join().unwrap().unwrap_err()
    })
}

/// The user sees that a build waits. It leaves the line with its agent, and
/// with the turn that called it.
#[test]
fn a_build_waits_until_its_agent_or_turn_ends() {
    let agent = agent();
    let held = agent.leases.acquire(LeaseKind::Command, "other").unwrap();

    let turn = agent.mode.for_turn(ExecutionMode::Build);
    let why = ended_while_it_waits(&agent, || drop(turn));
    assert!(why.contains("it was stopped while it waited"), "{why}");

    let why = ended_while_it_waits(&agent, || agent.zone.stop.stop());
    assert!(why.contains("it was stopped while it waited"), "{why}");
    assert_eq!(agent.activity.doing().now, None);
    CommandLeases::release(&agent.leases, held);
}

/// Regression: with its own build in the only place, an agent stopped the time
/// limit of its turn with a second build that waited for the first.
#[test]
fn a_wait_for_its_own_build_takes_time_of_the_turn() {
    let agent = agent();
    let own = agent.zone.wait_for_place(&BUILD, &[], &RunStop::default());
    ended_while_it_waits(&agent, || agent.zone.stop.stop());
    assert_eq!(agent.waits.total(), Duration::ZERO);
    drop(own);
}

/// Between two turns there is no turn to end with, so accepted code can still
/// reach the agent's files.
#[test]
fn a_command_between_turns_gets_its_place() {
    let agent = agent();
    drop(agent.mode.for_turn(ExecutionMode::Build));
    let place = agent.zone.wait_for_place(&BUILD, &[], &RunStop::default());
    assert!(place.is_ok());
}

/// An open tool takes no place of a build, and is refused at once when there is
/// none: waiting, it could wait for itself.
#[test]
fn a_tool_never_waits() {
    let agent = agent();
    let _build = agent.leases.acquire(LeaseKind::Command, TASK).unwrap();
    let tool = CommandSetup {
        place: LeaseKind::Tool,
        ..BUILD
    };
    let _open = agent.zone.place_now(&tool).unwrap();
    let why = agent.zone.place_now(&tool).err().unwrap();
    assert!(why.contains(NOT_STARTED), "{why}");
}
