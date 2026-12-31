use std::path::{Path, PathBuf};
use std::sync::Arc;

use collective::plan::Plan;
use collective::team::Team;

use crate::agent_activity::Changes;
use crate::team_areas::ProjectAreas;
use crate::team_files::TeamFiles;
use crate::team_goals::{Goals, NewGoal};

const EXAMPLE: &str = include_str!("../../collective/src/plan/example.toml");
const TASK: &str = "save-tokens";
const AGENT: &str = "claude-1";
const DAYS: u32 = 30;

fn empty(dir: &Path) -> Goals {
    Goals::new(
        Arc::new(Changes::default()),
        TeamFiles::new(dir, DAYS),
        ProjectAreas::new(dir),
    )
}

fn at_work(dir: &Path) -> (Goals, String) {
    let goals = empty(dir);
    let new = NewGoal {
        repo_root: PathBuf::from("/p"),
        backend: "claude".to_owned(),
        team: Team::new(Plan::from_toml(EXAMPLE).unwrap()).unwrap(),
        max_tokens: None,
        area: None,
    };
    let id = goals.add(new).unwrap();
    assert!(goals.start(&id, TASK, |goal| goal.team.start(TASK, AGENT).is_ok()));
    (goals, id)
}

/// The end of the daemon cuts turns and tests. The next one must find the
/// goal as it was before, and not that its agents failed.
#[test]
fn what_the_end_cuts_changes_no_goal() {
    let dir = tempfile::tempdir().unwrap();
    let (goals, id) = at_work(dir.path());
    goals.change(&id, |goal| goal.hold(TASK, "do it"));
    let tests = goals.look(&id, crate::team_goals::Goal::tests).unwrap();
    goals.freeze();
    assert!(tests.is_stopped());
    assert_eq!(goals.change(&id, |goal| goal.team.pause("cut")), None);
    assert!(!goals.start(&id, "show-tokens", |_| true));
    goals.spent(&id, TASK, 30);

    let next = empty(dir.path());
    assert_eq!(next.load(true).unwrap(), [id.as_str()]);
    let looked = next.look(&id, |goal| {
        assert_eq!(goal.team.paused(), None, "it goes on by itself");
        assert_eq!(goal.team.tokens(), 30, "what was spent counts");
        assert_eq!(goal.held(TASK), Some("do it"));
        goal.working()
    });
    assert_eq!(looked.unwrap(), [(TASK.to_owned(), AGENT.to_owned())]);
}

#[test]
fn what_is_held_goes_once_its_turn_starts() {
    let dir = tempfile::tempdir().unwrap();
    let (goals, id) = at_work(dir.path());
    goals.change(&id, |goal| {
        goal.hold(TASK, "first");
        goal.hold(TASK, "last");
        assert_eq!(goal.held(TASK), Some("last"));
        goal.give_held(TASK);
        assert_eq!(goal.held(TASK), None);
    });
}

#[test]
fn a_team_goes_on_only_without_the_user() {
    let dir = tempfile::tempdir().unwrap();
    let (goals, id) = at_work(dir.path());
    assert!(goals.can_go_on(false), "an agent works");
    // Nothing moves before the user goes on with the only one.
    goals.change(&id, |goal| goal.team.pause_agent(TASK, AGENT));
    assert!(!goals.can_go_on(false), "the user paused it");
    goals.change(&id, |goal| goal.team.go_on_with(TASK));
    goals.change(&id, |goal| goal.team.pause("you paused it"));
    assert!(!goals.can_go_on(true));
    goals.change(&id, |goal| {
        goal.go_on(None);
        goal.team.passed(TASK, AGENT).unwrap();
    });
    // Its work waits for the review.
    let ready = !goals.ready(&id).unwrap().is_empty();
    assert_eq!(goals.can_go_on(true), ready);
    assert!(!goals.can_go_on(false), "a new agent has no place");
    assert_eq!(goals.open(), 1);
    goals.change(&id, crate::team_goals::Goal::stop);
    assert!(!goals.can_go_on(true));
    assert_eq!(goals.open(), 0);
}
