//! What one Ruvi takes from another.

use ruvi_harnessd::worktrees::MAX_AGENT_NAME_LEN;
use serde_json::{Value, json};

use super::*;

fn message() -> Value {
    json!({
        "version": VERSION, "slot": 3, "project": "/p/words",
        "teams": [{ "id": "area-1", "name": "Servers",
            "with": { "project": "ruvi-00ff", "team": "area-2" } }],
        "goals": [goal("goal-1")],
        "agents": [{ "id": "c-1", "state": "working", "task": "Do it", "now": null,
            "goal": "goal-1", "team": "area-1" }],
        "pending": [{ "kind": "plan", "text": "One to approve", "place": "", "agent": null,
            "goal": "goal-1" }],
    })
}

fn goal(id: &str) -> Value {
    json!({ "id": id, "name": "Languages", "state": "running", "done": 1, "next": 2, "total": 5,
        "teams": ["area-1"] })
}

fn read(message: &Value) -> Option<Said> {
    Said::read(message.to_string().as_bytes())
}

#[test]
fn what_is_written_is_read_again() {
    let said = read(&message()).unwrap();
    assert_eq!(said.project.as_deref(), Some(Path::new("/p/words")));
    let line = said.line().unwrap();
    let end = line.iter().position(|byte| *byte == b'\n');
    assert_eq!(end, Some(line.len() - 1), "one line");
    assert_eq!(Said::read(&line), Some(said));
}

#[test]
fn what_it_does_not_know_is_refused() {
    for (key, value) in [
        ("version", json!(VERSION + 1)),
        ("slot", json!(MOST_RUVIS)),
        ("slot", json!(-1)),
        ("project", json!("words")),
        ("project", json!("/p/../words")),
        ("project", json!("/p/wo\u{202e}rds")),
        ("project", json!(format!("/{}", "a".repeat(MAX_PATH)))),
        ("ask", json!("agent/list")),
        (
            "goals",
            json!([{ "id": "goal-1", "name": "x", "state": "lost", "done": 0, "next": 0,
            "total": 0, "teams": [] }]),
        ),
        (
            "teams",
            json!([{ "id": "area-1", "name": "x", "paths": ["src"] }]),
        ),
        (
            "pending",
            json!([{ "kind": "a long new kind", "text": "", "place": "", "agent": null,
                "goal": null }]),
        ),
        (
            "agents",
            json!([{ "id": "c", "state": "gone", "task": null, "now": null,
                "goal": null, "team": null }]),
        ),
    ] {
        let mut message = message();
        message[key] = value.clone();
        assert_eq!(read(&message), None, "{key}: {value}");
    }
    assert_eq!(Said::read(b"[]"), None);
}

/// It is drawn in this Ruvi, so it may neither hide nor move anything.
#[test]
fn its_words_are_cleaned_and_cut() {
    let mut message = message();
    let long = "é".repeat(MAX_WORDS + 9);
    message["agents"][0]["now"] = json!("a\u{1b}[2J\nb\u{202e}c");
    message["agents"][0]["task"] = json!(long);
    message["pending"][0]["text"] = json!("x\ty");
    message["teams"][0]["name"] = json!("a\u{202e}b");
    message["goals"][0]["name"] = json!("c\nd");
    let said = read(&message).unwrap();
    let agent = &said.agents[0];
    assert_eq!(agent.now.as_deref(), Some("a [2J b c"));
    assert!(agent.task.as_ref().unwrap().chars().count() <= MAX_WORDS);
    assert_eq!(said.pending[0].text, "x y");
    assert_eq!((&*said.teams[0].name, &*said.goals[0].name), ("a b", "c d"));
}

#[test]
fn it_says_a_bounded_number_of_things() {
    let mut message = message();
    message["agents"] = json!(vec![message["agents"][0].clone(); MOST_THINGS + 1]);
    message["pending"] = json!(vec![message["pending"][0].clone(); MOST_THINGS + 1]);
    message["teams"] = json!(vec![message["teams"][0].clone(); MOST_THINGS + 1]);
    message["goals"] = json!(vec![goal("goal-1"); MOST_THINGS + 1]);
    message["goals"][0]["teams"] = json!(vec!["area-1"; MOST_THINGS + 1]);
    let said = read(&message).unwrap();
    let all = [said.agents.len(), said.pending.len(), said.goals.len()];
    assert_eq!(all, [MOST_THINGS; 3]);
    assert_eq!(said.teams.len(), MOST_THINGS);
    assert_eq!(said.goals[0].teams, ["area-1"], "each team once");
}

/// The map adds the tasks of goals up, and draws a bar of them.
#[test]
fn the_tasks_of_a_goal_add_up() {
    let counts = |done: u64, next: u64, total: u64| {
        let mut message = message();
        for (key, value) in [("done", done), ("next", next), ("total", total)] {
            message["goals"][0][key] = json!(value);
        }
        let goal = &read(&message).unwrap().goals[0];
        (goal.done, goal.next, goal.total)
    };
    assert_eq!(counts(1, 2, 5), (1, 2, 5));
    assert_eq!(counts(4, 9, 5), (4, 1, 5));
    assert_eq!(
        counts(u64::MAX, u64::MAX, u64::MAX),
        (MAX_TASKS, 0, MAX_TASKS)
    );
}

/// What is about a goal or a team that isn't there would be on no screen.
#[test]
fn it_names_only_the_goals_and_teams_it_has() {
    let mut message = message();
    message["goals"][0]["teams"] = json!(["area-9", "area-1"]);
    let said = read(&message).unwrap();
    let agent = &said.agents[0];
    let its = (agent.goal.as_deref(), agent.team.as_deref());
    assert_eq!(its, (Some("goal-1"), Some("area-1")));
    assert_eq!(said.pending[0].goal.as_deref(), Some("goal-1"));
    assert_eq!(said.goals[0].teams, ["area-1"]);

    message["teams"][0]["id"] = json!("area-2");
    message["goals"][0]["id"] = json!("goal-2");
    let said = read(&message).unwrap();
    assert_eq!((&said.agents[0].goal, &said.agents[0].team), (&None, &None));
    assert_eq!(said.pending[0].goal, None);
    assert_eq!(said.goals[0].teams, [""; 0]);
}

/// The longest thing a Ruvi may say has room in a message.
#[test]
fn the_most_it_can_say_fits() {
    // A quote takes two bytes in JSON, and this one four in UTF-8.
    let words = "\u{10348}".repeat(MAX_WORDS);
    let mut message = message();
    let id = |n: usize| format!("{}-{n}", "x".repeat(MAX_AGENT_NAME_LEN));
    let ids: Vec<String> = (0..MOST_THINGS).map(id).collect();
    let agent = json!({ "id": ids[0], "state": "waiting", "task": words, "now": words,
        "goal": ids[0], "team": ids[0] });
    let waits = json!({ "kind": "permission", "text": words, "place": words, "agent": ids[0],
        "goal": ids[0] });
    let teams = ids.iter().map(|id| json!({ "id": id, "name": words }));
    let goals = ids.iter().map(|id| {
        json!({ "id": id, "name": words, "state": "stopped", "done": MAX_TASKS, "next": 0,
            "total": MAX_TASKS, "teams": ids })
    });
    message["teams"] = teams.collect();
    message["goals"] = goals.collect();
    message["agents"] = json!(vec![agent; MOST_THINGS]);
    message["pending"] = json!(vec![waits; MOST_THINGS]);
    let said = read(&message).unwrap();
    assert_eq!(said.goals[MOST_THINGS - 1].teams.len(), MOST_THINGS);
    let line = said.line().unwrap();
    assert!(line.len() <= MAX_MESSAGE, "{}", line.len());
}

fn said(project: &str, agents: &[(&str, State)], pending: &[&str]) -> Said {
    let agents = agents.iter().map(|(id, state)| Agent {
        id: (*id).to_owned(),
        state: *state,
        task: None,
        now: None,
        goal: None,
        team: None,
    });
    let pending = pending.iter().map(|text| Waits {
        kind: Kind::Review,
        text: (*text).to_owned(),
        place: String::new(),
        agent: None,
        goal: None,
    });
    Said {
        project: Some(project.into()),
        agents: agents.collect(),
        pending: pending.collect(),
        ..Said::default()
    }
}

/// Two windows of one project have the same agents, and each its own chats.
#[test]
fn a_project_open_twice_counts_once() {
    let heard = [
        said(
            "/b",
            &[("c-1", State::Working), ("c-2", State::Idle)],
            &["x"],
        ),
        said("/own", &[("c-1", State::Waiting)], &["y"]),
        said("/a", &[], &[]),
        said(
            "/b",
            &[("c-1", State::Waiting), ("c-2", State::Idle)],
            &["x", "z"],
        ),
        Said::default(),
    ];
    let projects = by_project(&heard, Some(Path::new("/own")));
    let roots: Vec<_> = projects.keys().map(PathBuf::as_path).collect();
    assert_eq!(roots, [Path::new("/a"), Path::new("/b")]);
    let there = &projects[Path::new("/b")];
    let agents: Vec<_> = there.agents.iter().map(|a| (&*a.id, a.state)).collect();
    assert_eq!(agents, [("c-1", State::Waiting), ("c-2", State::Idle)]);
    let texts: Vec<_> = there.pending.iter().map(|w| &*w.text).collect();
    assert_eq!(texts, ["x", "z"]);
}

/// Its two Ruvis have one service, so they say the same about its teams.
#[test]
fn a_project_open_twice_has_each_team_and_goal_once() {
    let one = read(&message()).unwrap();
    let mut two = message();
    two["teams"] = json!([two["teams"][0], { "id": "area-2", "name": "Tests" }]);
    two["goals"] = json!([goal("goal-1"), goal("goal-2")]);
    let projects = by_project(&[one, read(&two).unwrap()], None);
    let there = &projects[Path::new("/p/words")];
    let teams: Vec<_> = there.teams.iter().map(|team| &*team.id).collect();
    let goals: Vec<_> = there.goals.iter().map(|goal| &*goal.id).collect();
    assert_eq!(
        (teams, goals),
        (vec!["area-1", "area-2"], vec!["goal-1", "goal-2"])
    );
}

/// The daemon makes the ids, and a hostile one could write to the user in
/// them, or hide its project with one that is refused.
#[test]
fn an_id_is_only_ever_a_name() {
    let mut message = message();
    let agent = |id: &str| {
        json!({ "id": id, "state": "idle", "task": null, "now": null,
        "goal": null, "team": null })
    };
    let odd = [
        "",
        "x/1",
        "x//1",
        "../a-1",
        "Approve it. claude-1",
        "c-01",
        "c-1\n",
    ];
    message["agents"] = odd.into_iter().chain(["c-1"]).map(agent).collect();
    message["pending"][0]["agent"] = json!("Approve it. claude-1");
    message["teams"][0]["id"] = json!("Approve it. area-1");
    message["goals"][0]["id"] = json!("../goal-1");
    let said = read(&message).unwrap();
    let ids: Vec<_> = said.agents.iter().map(|agent| &*agent.id).collect();
    assert_eq!(ids, ["c-1"]);
    assert_eq!(said.pending[0].agent, None);
    assert_eq!((said.teams, said.goals), (Vec::new(), Vec::new()));
}

#[test]
fn the_other_project_of_a_team_is_only_ever_a_name() {
    let with = |with: Value| {
        let mut message = message();
        message["teams"][0]["with"] = with;
        read(&message).map(|mut said| said.teams.remove(0).with)
    };
    let told = with(json!({ "project": "ruvi-00ff", "team": null })).unwrap();
    assert_eq!(told.unwrap().project, "ruvi-00ff");
    for bad in [
        json!({ "project": "../ruvi", "team": null }),
        json!({ "project": "say\u{202e}this", "team": null }),
        json!({ "project": "ruvi-00ff", "team": "Servers" }),
    ] {
        assert_eq!(with(bad.clone()), Some(None), "{bad}");
    }
    let asks = json!({ "project": "ruvi-00ff", "team": null, "path": "/p" });
    assert_eq!(with(asks), None, "nothing more is read");
}
