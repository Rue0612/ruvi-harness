use std::path::PathBuf;

use collective::plan::Plan;
use collective::team::Team;

use super::*;
use crate::quotas::GlobalQuotas;
use crate::team_goals::NewGoal;

const AGENT: &str = "claude";
const EXAMPLE: &str = include_str!("../../collective/src/plan/example.toml");
const HOUR: u64 = 3_600;

fn event(extra_usage: bool) -> QuotaExhaustedEvent {
    QuotaExhaustedEvent {
        provider_id: AGENT.to_owned(),
        reason: "You've hit your limit".to_owned(),
        retry_after_secs: Some(HOUR),
        http_status: Some(429),
        recoverable: true,
        extra_usage,
    }
}

/// A daemon whose plan ran out while two goals were at work.
fn stopped(extra_usage: bool) -> (tempfile::TempDir, Supervisor, [String; 2]) {
    let dir = tempfile::tempdir().unwrap();
    let supervisor = Supervisor::new(dir.path(), GlobalQuotas::default());
    let when = (now(), Some("at 15:24".to_owned()));
    supervisor
        .plans
        .ran_out(AGENT, &event(extra_usage), when, false);
    let goals = [(); 2].map(|()| {
        let new = NewGoal {
            repo_root: PathBuf::from("/p"),
            backend: AGENT.to_owned(),
            team: Team::new(Plan::from_toml(EXAMPLE).unwrap()).unwrap(),
            max_tokens: None,
            area: None,
        };
        let goal = supervisor.goals.add(new).unwrap();
        supervisor.pause_for_plan(&goal, AGENT);
        goal
    });
    (dir, supervisor, goals)
}

fn paused(supervisor: &Supervisor, goal: &str) -> Option<String> {
    let look = |goal: &crate::team_goals::Goal| goal.team.paused().map(str::to_owned);
    supervisor.goals.look(goal, look).unwrap()
}

fn answer(supervisor: &Supervisor, answer: &str) -> RpcResult {
    supervisor.handle_plan_answer(json!({ "agent": AGENT, "answer": answer }))
}

#[test]
fn two_goals_share_one_question() {
    let (_dir, supervisor, goals) = stopped(false);
    let plans = supervisor.list_plans();
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0]["goals"], json!(goals));
    assert_eq!(plans[0]["answer"], Value::Null);
    for goal in &goals {
        let why = paused(&supervisor, goal);
        assert_eq!(why.as_deref(), Some("claude has no usage left"));
    }

    answer(&supervisor, "now").unwrap();
    assert!(goals.iter().all(|goal| paused(&supervisor, goal).is_none()));
}

#[test]
fn waiting_goals_go_on_when_the_plan_renews() {
    let (_dir, supervisor, goals) = stopped(true);
    let told = |supervisor: &Supervisor| supervisor.list_goals()[0]["paused"].clone();
    assert_eq!(told(&supervisor), "claude has no usage left");
    answer(&supervisor, "wait").unwrap();
    assert_eq!(told(&supervisor), "goes on at 15:24 (claude plan)");
    supervisor.go_on_when_renewed(now());
    assert!(goals.iter().all(|goal| paused(&supervisor, goal).is_some()));
    supervisor.go_on_when_renewed(now() + 2 * HOUR);
    assert!(goals.iter().all(|goal| paused(&supervisor, goal).is_none()));
}

#[test]
fn a_daemon_that_leaves_lets_the_next_one_go_on() {
    let (_dir, supervisor, goals) = stopped(true);
    answer(&supervisor, "wait").unwrap();
    supervisor.life.stop();
    supervisor.go_on_when_renewed(now() + 2 * HOUR);
    assert_eq!(supervisor.list_plans()[0]["answer"], "wait");
    assert!(goals.iter().all(|goal| paused(&supervisor, goal).is_some()));
}

#[test]
fn stopped_goals_stay_paused() {
    let (_dir, supervisor, goals) = stopped(true);
    answer(&supervisor, "stop").unwrap();
    supervisor.go_on_when_renewed(now() + 2 * HOUR);
    assert!(goals.iter().all(|goal| paused(&supervisor, goal).is_some()));
}

#[test]
fn a_goal_the_user_paused_stays_paused() {
    let (_dir, supervisor, [one, other]) = stopped(false);
    supervisor
        .goals
        .change(&one, |goal| goal.team.pause("you paused it"));
    answer(&supervisor, "now").unwrap();
    assert_eq!(paused(&supervisor, &one).as_deref(), Some("you paused it"));
    assert_eq!(paused(&supervisor, &other), None);
}

#[test]
fn a_goal_that_stops_after_the_yes_goes_on() {
    let (_dir, supervisor, [one, _]) = stopped(true);
    answer(&supervisor, "extra").unwrap();
    supervisor.pause_for_plan(&one, AGENT);
    assert_eq!(paused(&supervisor, &one), None);
}

#[test]
fn only_a_known_answer_to_an_open_question_counts() {
    let (_dir, supervisor, _) = stopped(true);
    assert!(answer(&supervisor, "pay").is_err());
    assert!(answer(&supervisor, "now").is_err(), "it would cost money");
    let other = json!({ "agent": "other", "answer": "extra" });
    assert!(supervisor.handle_plan_answer(other).is_err());
}

#[test]
fn a_turn_that_ended_well_was_not_cut() {
    let near = event(true);
    assert!(!was_cut(&near, Some("end_turn")));
    assert!(!was_cut(&near, Some(STOP_CANCELLED)));
    assert!(was_cut(&near, Some(STOP_QUOTA)));
    assert!(was_cut(&event(false), Some("end_turn")), "an older driver");
}

#[test]
fn the_time_is_told_in_words() {
    // 1970-01-02 is a Friday in every zone west and east of London but a few.
    let told = local_time(Path::new(DATE_PROGRAM), 36 * HOUR, ANOTHER_DAY).unwrap();
    assert!(told.starts_with("on Fri 2 Jan at "), "{told}");
    let missing = Path::new("/nonexistent/date");
    assert_eq!(local_time(missing, 0, TODAY), None);
}
