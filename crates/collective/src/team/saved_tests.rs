use serde_json::{Value, json};

use super::tests::{failure, team, working};
use super::{AfterFailure, TaskState, Team, TeamError, Why};

fn read(saved: Value) -> Result<Team, String> {
    serde_json::from_value(saved).map_err(|err| err.to_string())
}

#[test]
fn a_saved_team_goes_on_where_it_was() {
    let mut team = working();
    team.failed("store", "claude-1", failure("a")).unwrap();
    team.start("view", "claude-2").unwrap();
    team.close("view", "claude-2", Why::Limit).unwrap();
    team.spent("view", 7);
    team.pause("lunch");
    let saved = json!(team);

    let mut again = read(saved.clone()).unwrap();
    assert_eq!(json!(again), saved);
    assert_eq!((again.paused(), again.tokens()), (Some("lunch"), 7));
    assert_eq!(again.work("store").unwrap().tries(), 1);
    again.go_on();
    again.start("view", "claude-3").unwrap();
    let after = again.close("view", "claude-3", Why::Ended);
    assert_eq!(after, Ok(AfterFailure::Stuck), "both agents count");
}

#[test]
fn a_saved_team_that_does_not_fit_its_plan_is_refused() {
    let mut saved = json!(team());
    saved["work"].as_object_mut().unwrap().remove("docs");
    let err = read(saved).unwrap_err();
    assert!(err.contains("not those of its plan"), "{err}");

    let mut saved = json!(team());
    saved["plan"]["task"][0]["after"] = json!(["nobody"]);
    let err = read(saved).unwrap_err();
    assert!(err.contains("plan is not valid"), "{err}");
}

#[test]
fn an_agent_that_was_lost_does_not_count() {
    let mut team = working();
    assert_eq!(team.lost("store", "claude-9"), Err(TeamError::NotItsAgent));
    team.lost("store", "claude-1").unwrap();
    assert_eq!(team.state("store"), Some(TaskState::Next));
    team.start("store", "claude-2").unwrap();
    let after = team.close("store", "claude-2", Why::Ended);
    assert_eq!(after, Ok(AfterFailure::NewAgent));
}
