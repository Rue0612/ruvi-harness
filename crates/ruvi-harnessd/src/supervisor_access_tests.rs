use std::fs;

use collective::plan::Plan;
use collective::team::Team;

use super::*;
use crate::team_goals::NewGoal;
use crate::test_agent::{Fixture, ID, fixture};

const SCRIPT: &str = "./gen.sh --all";
const EXAMPLE: &str = include_str!("../../collective/src/plan/example.toml");

/// The daemon, with the agent's worktree, where it wrote a script.
fn asker() -> (Fixture, PathBuf) {
    let fx = fixture();
    let store = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
    let (worktree, _) = store.get_or_remake(ID, || store.head()).unwrap();
    fs::write(worktree.path.join("gen.sh"), "one\n").unwrap();
    (fx, worktree.path)
}

fn ask(fx: &Fixture, why: &str) {
    let talk = AgentTalk {
        supervisor: fx.sup.clone(),
        root: fx.repo.clone(),
        agent: ID.to_owned(),
    };
    talk.ask(why);
}

fn who(fx: &Fixture) -> Who {
    Who {
        root: fx.repo.clone(),
        agent: ID.to_owned(),
    }
}

fn check(fx: &Fixture, command: &str) -> Result<Value, i64> {
    fx.call("access/check", &json!({ "command": command }))
}

fn yes(fx: &Fixture, command: &str, always: bool) -> Value {
    let seen = check(fx, command).unwrap()["seen"].clone();
    json!({ "command": command, "seen": seen, "always": always })
}

fn answer(fx: &Fixture, allow: &Value) -> Result<Value, i64> {
    let request = fx.sup.list_access()[0]["request"].clone();
    fx.call(
        "access/answer",
        &json!({ "request": request, "allow": allow }),
    )
}

#[test]
fn the_user_allows_what_they_wrote_once() {
    let (fx, _) = asker();
    ask(&fx, "make the icons");
    let listed = fx.sup.list_access();
    assert_eq!(listed[0]["id"], ID);
    assert_eq!(listed[0]["why"], "make the icons");
    assert_eq!(listed[0]["repoRoot"], json!(fx.repo));

    answer(&fx, &yes(&fx, SCRIPT, false)).unwrap();
    assert_eq!(fx.sup.list_access().len(), 0);
    let once = fx.sup.requests.once(&who(&fx));
    assert_eq!(once[0].command().text(), SCRIPT);
    assert_eq!(fx.sup.allowed.list(&fx.repo).unwrap().len(), 0);
    let news = fx.sup.requests.turn_starts(&who(&fx)).unwrap();
    assert!(news.ends_with(SCRIPT) && news.contains("once"), "{news}");
}

#[test]
fn always_puts_it_in_the_list_of_the_project() {
    let (fx, _) = asker();
    ask(&fx, "make the icons");
    answer(&fx, &yes(&fx, SCRIPT, true)).unwrap();
    let list = fx.sup.allowed.list(&fx.repo).unwrap();
    assert_eq!(list[0].command().text(), SCRIPT);
    assert_eq!(fx.sup.requests.once(&who(&fx)).len(), 0);
}

/// A no is never told, and allows nothing.
#[test]
fn a_no_only_takes_the_request_away() {
    let (fx, _) = asker();
    ask(&fx, "make the icons");
    answer(&fx, &Value::Null).unwrap();
    assert_eq!(fx.sup.list_access().len(), 0);
    assert_eq!(fx.sup.requests.once(&who(&fx)).len(), 0);
    assert_eq!(fx.sup.allowed.list(&fx.repo).unwrap().len(), 0);
    assert_eq!(fx.sup.requests.turn_starts(&who(&fx)), None);
}

/// The agent changes the script while the user reads the card.
#[test]
fn a_yes_is_for_the_files_the_user_was_told_of() {
    let (fx, worktree) = asker();
    ask(&fx, "make the icons");
    let read = yes(&fx, SCRIPT, true);
    fs::write(worktree.join("gen.sh"), "planted\n").unwrap();
    assert_eq!(answer(&fx, &read), Err(INVALID_PARAMS));
    let mut other = yes(&fx, SCRIPT, true);
    other["command"] = json!("./gen.sh --other");
    assert_eq!(answer(&fx, &other), Err(INVALID_PARAMS));
    assert_eq!(fx.sup.allowed.list(&fx.repo).unwrap().len(), 0);
    assert_eq!(fx.sup.list_access().len(), 1, "it still waits");
}

#[test]
fn the_check_names_the_files_that_are_not_the_users() {
    let (fx, _) = asker();
    let seen = check(&fx, SCRIPT).unwrap();
    assert_eq!(seen["differs"], json!(["gen.sh"]), "the user has none");
    fs::write(fx.repo.join("gen.sh"), "one\n").unwrap();
    assert_eq!(check(&fx, SCRIPT).unwrap()["differs"], json!([]));
    fs::write(fx.repo.join("gen.sh"), "two\n").unwrap();
    assert_eq!(check(&fx, SCRIPT).unwrap()["differs"], json!(["gen.sh"]));
    for bad in ["", "sh -c x; rm y", "a | b"] {
        assert_eq!(check(&fx, bad), Err(INVALID_PARAMS), "{bad:?}");
    }
    assert_eq!(fx.sup.allowed.list(&fx.repo).unwrap().len(), 0);
}

#[test]
fn only_a_request_that_waits_has_an_answer() {
    let (fx, _) = asker();
    let allow = yes(&fx, SCRIPT, true);
    for request in ["", "request-1", "../x"] {
        let params = json!({ "request": request, "allow": allow });
        assert_eq!(fx.call("access/answer", &params), Err(INVALID_PARAMS));
    }
    assert_eq!(fx.sup.allowed.list(&fx.repo).unwrap().len(), 0);
}

/// In a team it waits in the team, and the answer comes as a letter.
#[test]
fn an_agent_of_a_team_asks_for_its_task() {
    let (fx, _) = asker();
    let team = Team::new(Plan::from_toml(EXAMPLE).unwrap()).unwrap();
    let goal = fx.sup.goals.add(NewGoal {
        repo_root: fx.repo.clone(),
        backend: "claude".to_owned(),
        team,
        max_tokens: None,
        area: None,
    });
    let goal = goal.unwrap();
    let start = |goal: &mut crate::team_goals::Goal| goal.team.start("save-tokens", ID).unwrap();
    fx.sup.goals.change(&goal, start).unwrap();
    ask(&fx, "make the icons");
    ask(&fx, "and more");
    assert_eq!(fx.sup.requests.waiting().len(), 0);
    let listed = fx.sup.list_access();
    assert_eq!(listed.len(), 1, "one waits for each agent");
    assert_eq!(listed[0]["task"], "save-tokens");
    assert_eq!(listed[0]["goal"], json!(goal));
    answer(&fx, &yes(&fx, SCRIPT, false)).unwrap();
    assert_eq!(fx.sup.list_access().len(), 0);
    assert_eq!(fx.sup.requests.once(&who(&fx)).len(), 1);
}
