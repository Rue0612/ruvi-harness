//! A turn of a team's agent that can't start, with a running agent.

use std::time::{Duration, Instant};

use collective::plan::Plan;
use collective::team::Team;

use super::*;
use crate::chats::ChatKey;
use crate::lifetime::{Kind, Leaving};
use crate::team_goals::{Goal, NewGoal};

/// Nobody knows what was spent, so its turn doesn't start. It must still get
/// its task once the user goes on.
#[test]
fn an_agent_of_a_team_keeps_its_task_when_its_turn_is_refused() {
    const BRIEF: &str = "the brief";
    let fx = fixture();
    let _slot = fx.attach_running_agent();
    let plan = Plan::from_toml(include_str!("../../collective/src/plan/example.toml")).unwrap();
    let task = plan.tasks[0].id.clone();
    let new = NewGoal {
        repo_root: fx.repo.clone(),
        backend: "claude".to_owned(),
        team: Team::new(plan).unwrap(),
        max_tokens: None,
        area: None,
    };
    let goal = fx.sup.goals.add(new).unwrap();
    let started = fx
        .sup
        .goals
        .change(&goal, |goal| goal.team.start(&task, ID).is_ok());
    assert_eq!(started, Some(true));
    std::fs::write(fx.sup.shared.path().join("day-spend.json"), "").unwrap();

    let busy = fx.sup.life.enter(Kind::Turn).unwrap();
    fx.sup.work_on(&goal, &task, ID, BRIEF.to_owned(), busy);
    let paused = || {
        let look = |goal: &Goal| goal.team.paused().map(str::to_owned);
        fx.sup.goals.look(&goal, look).flatten()
    };
    let start = Instant::now();
    while paused().is_none() {
        assert!(start.elapsed() < Duration::from_secs(20), "it never pauses");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(paused().unwrap().contains("day-spend.json"));
    // Kept again right after the pause.
    std::thread::sleep(Duration::from_millis(200));
    let look = |goal: &Goal| goal.held(&task).map(str::to_owned);
    assert_eq!(
        fx.sup.goals.look(&goal, look).flatten().as_deref(),
        Some(BRIEF)
    );
}

/// Else it asks for a place again and again until the daemon ends.
#[test]
fn a_team_waits_quietly_while_the_daemon_retires() {
    let table = json!({ "agents": { "claude": { "kind": "driver", "command": ["/bin/true"] } } });
    let (config, problem) = HarnessConfig::from_value(&table);
    assert_eq!(problem, None);
    let fx = fixture_with_config(config);
    let plan = Plan::from_toml(include_str!("../../collective/src/plan/example.toml")).unwrap();
    let new = NewGoal {
        repo_root: fx.repo.clone(),
        backend: "claude".to_owned(),
        team: Team::new(plan).unwrap(),
        max_tokens: None,
        area: None,
    };
    let goal = fx.sup.goals.add(new).unwrap();
    let _ruvi = fx.sup.life.attach().unwrap();
    let _turn = fx.sup.life.enter(Kind::Turn).unwrap();
    assert!(fx.sup.life.retire(false));
    assert_ne!(fx.sup.goals.ready(&goal).unwrap(), Vec::<String>::new());

    let before = fx.sup.agents.changes().count();
    fx.sup.run_goal(&goal);
    std::thread::sleep(Duration::from_millis(500));
    let told = fx.sup.agents.changes().count() - before;
    let paused = fx
        .sup
        .goals
        .look(&goal, |goal| goal.team.paused().map(str::to_owned));
    assert_eq!(paused, Some(None));
    assert!(told < 3, "told {told} times");
}

/// The daemon can end between giving an agent its task and its first turn. The
/// next one opens the same agent, so its chat stays although it has no message.
#[test]
fn an_agent_of_a_team_that_had_no_turn_yet_outlives_the_daemon() {
    let fx = fixture();
    let key = ChatKey::new(&fx.repo, ID).unwrap();
    let no_message = |sup: &Supervisor| sup.chats.change(&key, |chat| chat.title = None);
    no_message(&fx.sup).unwrap();
    let _slot = fx.attach_running_agent();
    let plan = Plan::from_toml(include_str!("../../collective/src/plan/example.toml")).unwrap();
    let task = plan.tasks[0].id.clone();
    let new = NewGoal {
        repo_root: fx.repo.clone(),
        backend: "claude".to_owned(),
        team: Team::new(plan).unwrap(),
        max_tokens: None,
        area: None,
    };
    let goal = fx.sup.goals.add(new).unwrap();
    let give = |goal: &mut Goal| goal.team.start(&task, ID).is_ok();
    assert!(fx.sup.goals.start(&goal, &task, give));
    fx.sup.leave(Leaving::Retired);
    assert!(fx.sup.chats.load(&key).is_ok(), "the end deleted it");

    let next = Supervisor::with_config(fx.tmp.path().join("data"), HarnessConfig::default());
    assert_eq!(next.goals.load(true).unwrap(), std::slice::from_ref(&goal));
    next.tidy_chats();
    assert!(next.chats.load(&key).is_ok(), "the start deleted it");

    // Nobody goes on with it any more.
    next.goals.change(&goal, |goal| goal.team.lost(&task, ID));
    next.tidy_chats();
    assert!(next.chats.load(&key).is_err());
}
