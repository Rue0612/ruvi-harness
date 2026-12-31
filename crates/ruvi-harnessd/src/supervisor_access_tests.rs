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
    ask_for(fx, Call::access(why));
}

fn ask_for(fx: &Fixture, call: Call) {
    let talk = AgentTalk {
        supervisor: fx.sup.clone(),
        root: fx.repo.clone(),
        agent: ID.to_owned(),
    };
    talk.ask(call);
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
fn the_check_shows_how_files_are_not_the_users() {
    let (fx, _) = asker();
    let changes = || check(&fx, SCRIPT).unwrap()["changes"].clone();
    let new = json!([{
        "path": "gen.sh", "was": "missing", "now": "file",
        "lines": [{ "added": "one" }, { "added": "" }],
    }]);
    assert_eq!(changes(), new, "the user has none");
    fs::write(fx.repo.join("gen.sh"), "one\n").unwrap();
    assert_eq!(changes(), json!([]));
    fs::write(fx.repo.join("gen.sh"), "two\n").unwrap();
    let other = json!([{ "removed": "two" }, { "added": "one" }, { "same": "" }]);
    assert_eq!(changes()[0]["lines"], other);
    fs::remove_file(fx.repo.join("gen.sh")).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", fx.repo.join("gen.sh")).unwrap();
    assert_eq!(changes()[0]["was"], "other", "it can't be read");
    for bad in ["", "sh -c x; rm y", "a | b"] {
        assert_eq!(check(&fx, bad), Err(INVALID_PARAMS), "{bad:?}");
    }
    assert_eq!(fx.sup.allowed.list(&fx.repo).unwrap().len(), 0);
}

/// Nobody can say yes to what they can't read.
#[test]
fn a_file_too_long_to_show_cant_be_allowed() {
    let (fx, worktree) = asker();
    fs::write(worktree.join("gen.sh"), "a\n".repeat(100_000)).unwrap();
    assert_eq!(check(&fx, SCRIPT), Err(INVALID_PARAMS));
}

/// The project allows [`SCRIPT`], and then the agent changed its file.
fn stopped() -> (Fixture, PathBuf) {
    let (fx, worktree) = asker();
    fs::write(fx.repo.join("gen.sh"), "one\n").unwrap();
    list(&fx, "add", SCRIPT).unwrap();
    fs::write(worktree.join("gen.sh"), "one\nplanted\n").unwrap();
    ask_for(&fx, Call::changed(SCRIPT));
    (fx, worktree)
}

fn list(fx: &Fixture, action: &str, command: &str) -> Result<Vec<String>, i64> {
    let params = json!({ "repoPath": fx.repo, "command": command });
    let answer = fx
        .sup
        .dispatch_access(&format!("access/{action}"), params)
        .map_err(|(code, _)| code)?;
    let commands = answer["commands"].as_array().unwrap().iter();
    let text = |one: &Value| one["command"].as_str().unwrap().to_owned();
    Ok(commands.map(text).collect())
}

fn changed(fx: &Fixture) -> Result<Value, i64> {
    let request = fx.sup.list_access()[0]["request"].clone();
    fx.call("access/changed", &json!({ "request": request }))
}

#[test]
fn a_changed_file_is_shown_and_allowed_again() {
    for always in [false, true] {
        let (fx, worktree) = stopped();
        assert_eq!(fx.sup.list_access()[0]["command"], SCRIPT);
        let shown = changed(&fx).unwrap();
        assert_eq!(shown["command"], SCRIPT);
        let lines = json!([{ "same": "one" }, { "added": "planted" }, { "same": "" }]);
        assert_eq!(shown["changes"][0]["lines"], lines);

        let allow =
            |command: &str| json!({ "command": command, "seen": shown["seen"], "always": always });
        let other = answer(&fx, &allow("./gen.sh --other"));
        assert_eq!(other, Err(INVALID_PARAMS), "the question is about one");
        answer(&fx, &allow(SCRIPT)).unwrap();
        assert_eq!(fx.sup.list_access().len(), 0);
        let once = fx.sup.requests.once(&who(&fx));
        assert_eq!(once.len(), usize::from(!always));
        let kept = fx.sup.allowed.list(&fx.repo).unwrap();
        assert_eq!(kept[0].changed_in(&worktree).is_empty(), always);
    }
}

/// The agent changes the file again while the user reads.
#[test]
fn a_yes_is_not_for_a_later_change() {
    let (fx, worktree) = stopped();
    let seen = changed(&fx).unwrap()["seen"].clone();
    fs::write(worktree.join("gen.sh"), "worse\n").unwrap();
    let allow = json!({ "command": SCRIPT, "seen": seen, "always": true });
    assert_eq!(answer(&fx, &allow), Err(INVALID_PARAMS));
    assert_eq!(fx.sup.list_access().len(), 1);
    assert!(
        !changed(&fx).unwrap()["changes"]
            .to_string()
            .contains("planted")
    );
}

/// Only a question about a change has a change to show.
#[test]
fn a_request_in_words_shows_no_change() {
    let (fx, _) = asker();
    ask(&fx, SCRIPT);
    assert_eq!(fx.sup.list_access()[0]["command"], Value::Null);
    assert_eq!(changed(&fx), Err(INVALID_PARAMS));
}

#[test]
fn the_user_adds_and_removes_commands() {
    let (fx, _) = asker();
    assert_eq!(list(&fx, "list", ""), Ok(vec![]));
    assert_eq!(list(&fx, "add", "a | b"), Err(INVALID_PARAMS));
    // The agent's script is not the project's.
    assert_eq!(list(&fx, "add", SCRIPT), Err(INVALID_PARAMS));
    list(&fx, "add", "typos docs").unwrap();
    let both = vec!["typos docs".to_owned(), "make".to_owned()];
    assert_eq!(list(&fx, "add", "make"), Ok(both.clone()));
    assert_eq!(list(&fx, "list", ""), Ok(both.clone()));
    assert_eq!(list(&fx, "remove", "typos"), Ok(both));
    assert_eq!(
        list(&fx, "remove", "typos docs"),
        Ok(vec!["make".to_owned()])
    );
}

/// Its question goes with it, and no other one.
#[test]
fn a_removed_command_asks_nothing_more() {
    let (fx, _) = stopped();
    list(&fx, "add", "make").unwrap();
    list(&fx, "remove", "make").unwrap();
    assert_eq!(fx.sup.list_access().len(), 1);
    list(&fx, "remove", SCRIPT).unwrap();
    assert_eq!(fx.sup.list_access().len(), 0);
    assert_eq!(fx.sup.requests.turn_starts(&who(&fx)), None);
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

/// The answer is refused, so it must not change what agents may do.
fn assert_refused(fx: &Fixture) {
    let kept = |command: &str| yes(fx, command, true);
    for allow in [kept("make"), yes(fx, SCRIPT, false)] {
        assert!(answer(fx, &allow).is_err());
    }
    assert_eq!(fx.sup.allowed.list(&fx.repo).unwrap().len(), 0);
    assert_eq!(fx.sup.requests.once(&who(fx)).len(), 0);
}

#[test]
fn an_answer_that_comes_too_late_for_a_team_allows_nothing() {
    let (fx, _) = asker();
    in_a_team(&fx);
    ask(&fx, "make the icons");
    fx.sup.goals.freeze();
    assert_refused(&fx);
}

#[test]
fn an_answer_that_comes_too_late_for_an_opened_agent_allows_nothing() {
    let (fx, _) = asker();
    let key = ChatKey::new(&fx.repo, ID).unwrap();
    fx.sup.project_chats.agents.add(&key, &fx.repo, "part");
    ask(&fx, "make the icons");
    fx.sup.life.stop();
    assert_refused(&fx);
}

/// Has the agent do a task of a team, and returns the team's goal.
fn in_a_team(fx: &Fixture) -> String {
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
    goal
}

/// In a team it waits in the team, and the answer comes as a letter.
#[test]
fn an_agent_of_a_team_asks_for_its_task() {
    let (fx, _) = asker();
    let goal = in_a_team(&fx);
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

    ask_for(&fx, Call::changed(SCRIPT));
    assert_eq!(fx.sup.list_access()[0]["command"], SCRIPT);
    assert_eq!(changed(&fx), Err(INVALID_PARAMS), "it is not in the list");
    list(&fx, "remove", SCRIPT).unwrap();
    assert_eq!(fx.sup.list_access().len(), 0);
}

/// Its request waits with its other calls, so a restart keeps it, and a yes
/// makes it go on.
#[test]
fn an_agent_that_the_projects_chat_opened_waits_and_goes_on() {
    let (fx, _) = asker();
    let key = ChatKey::new(&fx.repo, ID).unwrap();
    let agents = &fx.sup.project_chats.agents;
    agents.add(&key, &fx.repo, "part");
    let state = || agents.list(&fx.sup.agents)[0].clone();
    ask(&fx, "make the icons");
    ask(&fx, "make the icons");
    assert_eq!(fx.sup.list_access().len(), 1, "once");
    assert_eq!(state()["state"], "waiting");
    assert_eq!(state()["asks"], json!([]), "it is among the requests");
    assert_eq!(fx.sup.requests.waiting(), []);
    let saved = fx.sup.chats.load(&key).unwrap().opened.unwrap();
    assert_eq!(saved.asks.open().count(), 1);

    // A no is never told, so nothing goes on.
    answer(&fx, &Value::Null).unwrap();
    assert!(!agents.has_news(&key));
    assert_ne!(state()["state"], "working");

    ask(&fx, "make the icons");
    let once = yes(&fx, SCRIPT, false);
    answer(&fx, &once).unwrap();
    let start = std::time::Instant::now();
    while state()["state"] == "working" {
        assert!(start.elapsed() < std::time::Duration::from_secs(20));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // This fixture has no agent to start, and the answer is kept.
    assert_eq!(state()["state"], "failed");
    let news = agents.turn_starts(&key);
    assert!(news[0].ends_with(SCRIPT), "{news:?}");
}
