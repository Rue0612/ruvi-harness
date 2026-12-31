use collective::plan::Plan;
use collective::team::{Team, Why};
use serde_json::{Value, json};

use super::*;
use crate::config::HarnessConfig;
use crate::day_spend::DaySpend;
use crate::places::{Place, Places};
use crate::quotas::LeaseKind;
use crate::shared::SharedDir;
use crate::team_goals::{Goal, NewGoal};

fn daemon(dir: &std::path::Path) -> Supervisor {
    Supervisor::with_config(dir, HarnessConfig::default())
}

fn call(sup: &Supervisor, method: &str, params: &Value) -> Value {
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    sup.handle_request(&request).unwrap()
}

fn tokens(sup: &Supervisor) -> u64 {
    sup.quota_snapshot().usage.tokens_used
}

fn restart_at(dir: &std::path::Path, at: u64) {
    let bytes = serde_json::to_vec(&Restart { at }).unwrap();
    write_whole(dir, RESTART_FILE, &bytes).unwrap();
}

/// Only the daemon that takes the place of one that retired just now lets
/// teams go on, and only once.
#[test]
fn teams_go_on_only_right_after_a_retire() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for (why, goes_on) in [
        (Leaving::Retired, true),
        (Leaving::Stopped, false),
        (Leaving::Unused, false),
    ] {
        daemon(dir).leave(why);
        assert_eq!(daemon(dir).take_restart(), goes_on, "{why:?}");
        assert!(!daemon(dir).take_restart(), "it counts once");
    }
    for (at, goes_on) in [
        (now() - RESTART_WITHIN / 2, true),
        (now() - RESTART_WITHIN * 2, false),
        (now() + RESTART_WITHIN, false),
    ] {
        restart_at(dir, at);
        assert_eq!(daemon(dir).take_restart(), goes_on);
    }
    write_whole(dir, RESTART_FILE, b"{").unwrap();
    assert!(!daemon(dir).take_restart());
}

/// Closing Ruvi ends the daemon, so it must not clear a limit.
#[test]
fn what_was_spent_stays_until_the_user_asks_on_a_new_day() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let spend = json!({ "tokens": 40, "costMicros": 2 });
    call(&daemon(dir), "quota/record_usage", &spend);
    assert_eq!(tokens(&daemon(dir)), 40, "also after a crash");

    let old = DaySpend::new(&SharedDir::new(dir));
    assert!(!old.starts("2000-01-01").unwrap());
    let sup = daemon(dir);
    call(&sup, "agent/list", &json!({}));
    call(&sup, "daemon/status", &json!({}));
    assert_eq!(tokens(&sup), 40, "looking starts no day");
    // Refused, and still the first thing the user asks for.
    call(&sup, "team/go_on", &json!({ "goal": "goal-1" }));
    assert_eq!(tokens(&sup), 0);
    assert_eq!(tokens(&daemon(dir)), 0);
}

/// It spends too, so yesterday's count must not refuse it.
#[test]
fn a_search_for_problems_starts_a_day() {
    let tmp = tempfile::tempdir().unwrap();
    let sup = daemon(tmp.path());
    call(
        &sup,
        "quota/record_usage",
        &json!({ "tokens": 40, "costMicros": 2 }),
    );
    let days = DaySpend::new(&SharedDir::new(tmp.path()));
    assert!(!days.starts("2000-01-01").unwrap());
    call(&sup, "review/search_plan", &json!({}));
    assert_eq!(tokens(&sup), 40, "the question spends nothing");
    call(&sup, "review/search", &json!({}));
    assert_eq!(tokens(&sup), 0);
}

#[test]
fn a_limit_that_was_reached_holds_after_a_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let config = || HarnessConfig {
        max_session_tokens: 10,
        ..HarnessConfig::default()
    };
    let sup = Supervisor::with_config(tmp.path(), config());
    let spend = json!({ "tokens": 12, "costMicros": 0 });
    call(&sup, "quota/record_usage", &spend);
    let next = Supervisor::with_config(tmp.path(), config());
    assert!(next.check_session_budgets().is_err());
}

#[test]
fn every_kind_of_request_is_known() {
    for (method, kind) in [
        ("agent/prompt", Kind::Turn),
        ("team/answer", Kind::Turn),
        ("sign_in/start", Kind::SignIn),
        ("sign_in/cancel", Kind::Quick),
        ("review/proofs", Kind::Proof),
        ("chat/save", Kind::Quick),
        ("agent/list", Kind::Watch),
        ("turn/watch", Kind::Watch),
        ("daemon/status", Kind::Watch),
        ("no/such", Kind::Quick),
    ] {
        assert_eq!(kind_of(method), kind, "{method}");
    }
}

/// A turn is refused while the daemon retires, and its answer says that
/// nothing was done. The rest still works, so nothing typed is lost.
#[test]
fn a_retiring_daemon_refuses_only_turns() {
    let tmp = tempfile::tempdir().unwrap();
    let sup = daemon(tmp.path());
    let (_ruvi, _) = sup.attach().unwrap();
    let _turn = sup.enter("agent/prompt").unwrap();
    let answer = call(&sup, "daemon/retire", &json!({}));
    assert_eq!(answer["result"]["waitingFor"], 1);
    let status = call(&sup, "daemon/status", &json!({}));
    assert_eq!(status["result"]["retiring"], true);
    assert_eq!(status["result"]["waitingFor"], 1);
    assert_eq!(sup.enter("agent/prompt").unwrap_err().0, RESTARTING);
    drop(sup.enter("chat/save").unwrap());
    call(&sup, "daemon/stop", &json!({}));
    assert_eq!(sup.enter("chat/save").unwrap_err().0, RESTARTING);
}

const PLAN: &str = include_str!("../../collective/src/plan/example.toml");
/// The tasks of that plan, each with its agent.
const TASKS: [(&str, &str); 2] = [("save-tokens", "claude-1"), ("show-tokens", "claude-2")];

/// Whether a daemon with only the goal that `prepare` left ends by itself,
/// although the threads of that goal wake all the time.
fn ends_with(prepare: impl FnOnce(&Supervisor, &str)) -> bool {
    const GRACE: Duration = Duration::from_secs(1);
    const LONGEST: Duration = Duration::from_secs(10);

    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let made = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .arg(&repo)
        .status();
    assert!(made.unwrap().success());
    let agent = json!({ "kind": "driver", "command": ["/nonexistent"] });
    let table = json!({ "max_global_agents": 2, "agents": { "claude": agent } });
    let (config, problem) = HarnessConfig::from_value(&table);
    assert_eq!(problem, None);
    let sup = Supervisor::with_config(tmp.path().join("data"), config);
    let new = NewGoal {
        repo_root: repo.canonicalize().unwrap(),
        backend: "claude".to_owned(),
        team: Team::new(Plan::from_toml(PLAN).unwrap()).unwrap(),
        max_tokens: None,
        area: None,
    };
    let goal = sup.goals.add(new).unwrap();
    prepare(&sup, &goal);
    sup.run_goal(&goal);

    let (tell, ended) = std::sync::mpsc::channel();
    let waits = sup.clone();
    thread::spawn(move || tell.send(waits.wait_for_end(true, GRACE)));
    let start = std::time::Instant::now();
    let left = loop {
        sup.agents.changes().tell();
        if let Ok(why) = ended.recv_timeout(Duration::from_millis(20)) {
            break why == Leaving::Unused;
        }
        if start.elapsed() > LONGEST {
            break false;
        }
    };
    let paused = |goal: &Goal| goal.team.paused().map(str::to_owned);
    assert_eq!(sup.goals.look(&goal, paused), Some(None));
    left
}

#[test]
fn a_team_that_waits_for_the_user_keeps_no_daemon() {
    let stuck = |sup: &Supervisor, goal: &str| {
        sup.goals.change(goal, |goal| {
            for (task, agent) in TASKS {
                goal.team.start(task, agent).unwrap();
                goal.team.close(task, agent, Why::Stopped).unwrap();
            }
        });
    };
    assert!(ends_with(stuck));
}

/// The user's idle agents have every place, and nobody is there to end one.
#[test]
fn a_team_with_no_place_for_its_agent_keeps_no_daemon() {
    let full = |sup: &Supervisor, _: &str| {
        sup.acquire_agent_lease("claude").unwrap();
        sup.acquire_agent_lease("claude").unwrap();
    };
    assert!(ends_with(full));
}

/// That project's service gives them back when it ends, and then nothing
/// would start this one again.
#[test]
fn a_team_waits_for_a_place_that_another_project_has() {
    let mut held = Vec::new();
    let taken = |sup: &Supervisor, _: &str| held.extend(places(sup, 2));
    assert!(!ends_with(taken));
}

/// Two such services would wait for each other forever. The one that ends
/// gives the other its place.
#[test]
fn a_team_does_not_wait_for_others_while_its_project_has_a_place() {
    let mut held = Vec::new();
    let shared = |sup: &Supervisor, _: &str| {
        sup.acquire_agent_lease("claude").unwrap();
        held.extend(places(sup, 1));
    };
    assert!(ends_with(shared));
}

/// `count` places that another service has.
fn places(sup: &Supervisor, count: usize) -> Vec<Place> {
    let other = Places::new(&sup.shared);
    let take = |_| other.take(LeaseKind::Agent, usize::MAX).unwrap();
    (0..count).map(take).collect()
}
