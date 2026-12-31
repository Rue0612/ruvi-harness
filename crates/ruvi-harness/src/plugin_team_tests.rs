//! Keys on the map of teams against a fake daemon.

use super::super::tests::initialize;
use super::*;
use crate::test_daemon::{Ruvi, fake};

fn about(state: &str) -> OnTeam {
    let task = json!({ "id": "lua", "goal": "Add Lua", "state": state, "test": "lua_works",
        "agent": null, "closed": [{ "agent": "c-1", "why": "same_failure" }] });
    OnTeam {
        root: "/p".into(),
        goal: "goal-1".to_owned(),
        name: "More languages".to_owned(),
        task: serde_json::from_value(task).unwrap(),
        draft: None,
        unread: 0,
    }
}

fn wish(action: &str) -> Wish {
    Wish {
        action: action.to_owned(),
        text: String::new(),
    }
}

struct Rig {
    plugin: Plugin,
    ruvi: Ruvi,
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    _dir: tempfile::TempDir,
}

impl Rig {
    async fn new() -> Self {
        let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
        let task = json!({ "id": "lua", "goal": "g", "state": "needs_review", "agent": "c-2" });
        let goal = json!({ "id": "goal-1", "name": "n", "repoRoot": "/p", "state": "running",
            "done": 0, "tasks": [task] });
        let asked = fake(
            dir.path(),
            &[
                ("team/stop", json!({})),
                ("team/accept", json!({})),
                ("plan/answer", json!({})),
                ("agent/list", json!({ "agents": [], "goals": [goal] })),
            ],
        );
        let mut plugin = Plugin::new(ruvi.host.clone());
        initialize(&mut plugin, &["ui"], dir.path(), &json!("/p"));
        ruvi.skip().await;
        Self {
            plugin,
            ruvi,
            asked,
            _dir: dir,
        }
    }

    async fn wait_for(&self, method: &str) {
        let has = || self.asked.lock().unwrap().iter().any(|m| m == method);
        while !has() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

#[tokio::test]
async fn a_goal_stops_only_after_a_yes() {
    let mut rig = Rig::new().await;
    rig.plugin.team_action(about("working"), wish(STOP));
    let no = json!({ "choice": NOTHING });
    let asked = rig.ruvi.take("ui/confirm", &no).await;
    assert_eq!(asked["cancelId"], NOTHING);
    assert_eq!(asked["choices"][0]["id"], NOTHING, "selected at first");
    rig.plugin.team_action(about("working"), wish(STOP));
    // The no has reached the plugin once the next question comes.
    let yes = json!({ "choice": STOP });
    rig.ruvi.take("ui/confirm", &yes).await;
    rig.wait_for("team/stop").await;
    let stops = rig.asked.lock().unwrap();
    assert_eq!(stops.iter().filter(|m| *m == "team/stop").count(), 1);
}

/// The question about a plan that ran out names no agent, and says yes to
/// nothing by itself.
#[tokio::test]
async fn a_plan_that_ran_out_is_answered_once_for_its_goals() {
    let mut rig = Rig::new().await;
    let plan = json!({ "agent": "claude", "name": "Claude", "renews": "at 15:24",
        "renewed": false, "reason": "r", "extraUsage": true, "answer": null, "goals": [] });
    let doing = rig.plugin.doing(about("working")).unwrap();
    tokio::spawn(doing.answer_plan(serde_json::from_value(plan).unwrap()));
    let wait = json!({ "choice": "wait" });
    let asked = rig.ruvi.take("ui/confirm", &wait).await;
    let ids = asked["choices"].as_array().unwrap().iter();
    let ids: Vec<_> = ids.map(|choice| choice["id"].as_str().unwrap()).collect();
    assert_eq!(ids, [NOTHING, "wait", "extra", "stop"]);
    rig.wait_for("plan/answer").await;
}

#[tokio::test]
async fn a_refusal_of_the_daemon_is_told() {
    let mut rig = Rig::new().await;
    rig.plugin.team_action(about("working"), wish(PAUSE));
    let told = rig.ruvi.take("ui/notify", &json!(null)).await;
    assert!(told["message"].as_str().unwrap().contains("team/pause"));
}

/// The review you finished is your yes to the task it is of.
#[tokio::test]
async fn an_accepted_review_accepts_its_task() {
    let rig = Rig::new().await;
    rig.plugin.accepted(("/p".into(), "c-9".to_owned()));
    rig.plugin.accepted(("/p".into(), "c-2".to_owned()));
    rig.wait_for("team/accept").await;
    let asked = rig.asked.lock().unwrap();
    assert_eq!(asked.iter().filter(|m| *m == "team/accept").count(), 1);
}

#[tokio::test]
async fn a_task_is_done_without_a_review_only_after_a_yes() {
    let mut rig = Rig::new().await;
    for choice in [NOTHING, ACCEPT] {
        rig.plugin.team_action(about("needs_review"), wish(ACCEPT));
        let asked = rig
            .ruvi
            .take("ui/confirm", &json!({ "choice": choice }))
            .await;
        assert_eq!(asked["choices"][0]["id"], NOTHING, "selected at first");
        assert!(asked["message"].as_str().unwrap().contains("adds no code"));
    }
    rig.wait_for("team/accept").await;
    let asked = rig.asked.lock().unwrap();
    assert_eq!(asked.iter().filter(|m| *m == "team/accept").count(), 1);
}

/// A plugin whose team's agent `c-5` closed until the user answers a call.
async fn waiting() -> Rig {
    let ask = json!({ "tool": "shell", "summary": "ls", "input": "{}", "hash": "h-1" });
    let task = json!({ "id": "go", "goal": "g", "state": "needs_yes", "agent": "c-5",
        "asks": [ask] });
    closed_agent(task, &[]).await
}

/// A plugin whose team's agent `c-5` closed, with `task` in the pending list,
/// on a daemon that also answers `more`.
async fn closed_agent(task: Value, more: &[(&str, Value)]) -> Rig {
    let goal = json!({ "id": "goal-1", "name": "n", "repoRoot": "/p", "state": "running",
        "done": 0, "tasks": [task] });
    listing(json!({ "agents": [], "seen": 1, "goals": [goal] }), more).await
}

/// A plugin on a daemon whose `agent/list` says `now`, and that also answers
/// `more`.
async fn listing(now: Value, more: &[(&str, Value)]) -> Rig {
    let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
    let worktree = json!({ "id": "c-5", "path": "/w/c-5", "branch": "b", "base": "x",
        "locked": null, "missing": false });
    let mut answers = vec![
        ("agent/list", now),
        ("worktree/get", json!({ "worktree": worktree })),
        ("chat/place", json!({ "worktree": worktree["path"] })),
        // A chat that opens saves its lines, sooner or later than the test.
        ("chat/save", json!({ "saved": true })),
    ];
    answers.extend_from_slice(more);
    let asked = fake(dir.path(), &answers);
    let mut plugin = Plugin::new(ruvi.host.clone());
    initialize(&mut plugin, &["ui"], dir.path(), &json!("/p"));
    ruvi.skip().await;
    let (host, chats) = (ruvi.host.clone(), Chats::default());
    let socket = plugin.session.as_ref().unwrap().socket();
    plugin.waits.refresh(&host, &chats, &socket).await;
    Rig {
        plugin,
        ruvi,
        asked,
        _dir: dir,
    }
}

/// Answers Ruvi's calls up to one of `method`, and returns its parameters.
async fn until(rig: &mut Rig, method: &str) -> Value {
    loop {
        let call = tokio::time::timeout(Duration::from_secs(10), rig.ruvi.call());
        let call = call
            .await
            .unwrap_or_else(|_| panic!("no {method}: {:?}", rig.asked));
        let ids = json!({ "tab": 1, "input": 3, "flow": 7 });
        if call["method"] != "ui/confirm" {
            rig.ruvi.answer(&call, &ids);
        }
        if call["method"] == method {
            return call["params"].clone();
        }
    }
}

#[tokio::test]
async fn the_list_goes_to_the_question_and_starts_no_agent() {
    let mut rig = waiting().await;
    let id = "goal-1/go/h-1";
    rig.plugin.pending_open(json!({ "id": id }));
    let tab = until(&mut rig, "tab/open").await;
    assert_eq!(tab["root"], "/w/c-5");
    let focus = until(&mut rig, "tab/focus").await;
    assert_eq!(focus, json!({ "tab": 1, "block": 1 }));

    // The same from the card, and now the chat is open.
    let mut on = about("needs_yes");
    on.task = rig.plugin.waits.find(id).unwrap().about.task;
    rig.plugin.team_action(on, wish(OPEN));
    let focus = until(&mut rig, "tab/focus").await;
    assert_eq!(focus, json!({ "tab": 1, "block": 1 }));
    let asked = rig.asked.lock().unwrap();
    assert!(!asked.iter().any(|m| m == "chat/continue"), "{asked:?}");
}

#[tokio::test]
async fn work_to_review_in_the_list_opens_its_review_and_starts_no_agent() {
    let task = json!({ "id": "go", "goal": "g", "state": "needs_review", "agent": "c-5" });
    let prepared = json!({
        "base": "b".repeat(40),
        "head": "c".repeat(40),
        "plan": {
            "changes": [{ "path": "new.rs", "base": null, "baseSha256": null, "text": "x\n" }],
            "leftOut": [],
            "skipped": { "symlinks": 0, "submodules": 0, "unsafePaths": 0, "other": 0 },
        },
        "walkthrough": null,
    });
    let more = [
        ("chat/list", json!({ "chats": [{ "id": "c-5" }] })),
        ("chat/read", json!({ "blocks": [], "next": null })),
        ("chat/save", json!({ "saved": true })),
        ("daemon/status", json!({ "writePolicy": "review" })),
        ("review/prepare", prepared),
    ];
    let mut rig = closed_agent(task, &more).await;
    rig.plugin.pending_open(json!({ "id": "goal-1/go" }));
    until(&mut rig, "review/propose").await;
    let asked = rig.asked.lock().unwrap();
    assert!(!asked.iter().any(|m| m == "chat/continue"), "{asked:?}");
}

/// After Ruvi closed with a review open, and nothing of a team.
#[tokio::test]
async fn a_review_that_waits_in_a_saved_chat_is_listed_and_opens_it() {
    let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
    let chat = json!({ "id": "c-5", "title": "Fix it" });
    let worktree = json!({ "id": "c-5", "branch": "b", "path": "/wt", "missing": false });
    let answers = [
        ("agent/list", json!({ "agents": [], "seen": 1 })),
        ("chat/waiting", json!({ "chats": [chat] })),
        ("chat/list", json!({ "chats": [chat] })),
        ("chat/place", json!({ "worktree": "/wt" })),
        ("worktree/get", json!({ "worktree": worktree })),
        ("chat/read", json!({ "blocks": [], "next": null })),
    ];
    fake(dir.path(), &answers);
    let mut plugin = Plugin::new(ruvi.host.clone());
    initialize(&mut plugin, &["ui"], dir.path(), &json!("/p"));
    ruvi.skip().await;
    let session = plugin.session.clone().unwrap();
    plugin.follow_waits(&session);
    let item = loop {
        let sent = ruvi.take("ui/pending", &Value::Null).await;
        if let Some(item) = sent["items"].get(0) {
            break item.clone();
        }
    };
    assert_eq!(item["text"], "Fix it");
    plugin.pending_open(json!({ "id": item["id"] }));
    let opened = ruvi.take("tab/open", &Value::Null).await;
    assert!(
        opened["title"].as_str().unwrap().contains("c-5"),
        "{opened}"
    );
}

#[tokio::test]
async fn a_thing_of_the_list_and_its_chat_go_to_the_card() {
    let mut rig = waiting().await;
    let id = "goal-1/go/h-1";
    rig.plugin.pending_open(json!({ "id": id, "map": true }));
    let map = until(&mut rig, "ui/flow/open").await;
    let focus = until(&mut rig, "ui/flow/focus").await;
    let nodes = map["nodes"].as_array().unwrap();
    let card = nodes.iter().find(|node| node["id"] == focus["node"]);
    assert_eq!(card.unwrap()["title"], "c-5");

    rig.plugin.pending_open(json!({ "id": id }));
    until(&mut rig, "tab/focus").await;
    rig.plugin.chat_map(json!({ "tab": 1 }));
    let again = until(&mut rig, "ui/flow/focus").await;
    assert_eq!(again["flow"], 7);
    let again = until(&mut rig, "ui/flow/focus").await;
    assert_eq!(again["node"], focus["node"]);

    // A chat with no card opens the map, where the user left it.
    rig.plugin.chat_map(json!({ "tab": 99 }));
    let map = until(&mut rig, "ui/flow/focus").await;
    assert_eq!(map, json!({ "flow": 7 }));

    rig.plugin.pending_open(json!({ "id": "gone" }));
    let told = until(&mut rig, "ui/notify").await;
    assert_eq!(told["message"], NOT_WAITING);
}

/// An agent of no team waits for nothing here, and its chat has a card too.
#[tokio::test]
async fn the_chat_of_an_agent_without_a_team_goes_to_its_card() {
    let agent = json!({ "id": "c-5", "repoRoot": "/p", "worktree": "/w/c-5",
        "state": "idle", "task": "Fix it", "now": null });
    let saved = [("chat/read", json!({ "blocks": [], "next": null }))];
    let now = json!({ "agents": [agent], "seen": 1 });
    let mut rig = listing(now, &saved).await;
    rig.plugin.open_review("c-5".to_owned(), false);
    until(&mut rig, "tab/open").await;
    // The chat is known once Ruvi took this.
    until(&mut rig, "chat/pending").await;
    let known = async {
        while rig.plugin.chats.in_tab(1).is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), known)
        .await
        .unwrap();
    rig.plugin.chat_map(json!({ "tab": 1 }));
    let map = until(&mut rig, "ui/flow/open").await;
    let focus = until(&mut rig, "ui/flow/focus").await;
    let nodes = map["nodes"].as_array().unwrap();
    let card = nodes.iter().find(|node| node["id"] == focus["node"]);
    assert_eq!(card.unwrap()["title"], "Fix it");
}

#[tokio::test]
async fn a_goal_opens_the_projects_chat_about_it() {
    let more = [
        ("project_chat/open", json!({ "isThere": false })),
        ("chat/read", json!({ "blocks": [], "next": null })),
    ];
    let mut rig = listing(json!({ "agents": [], "seen": 1 }), &more).await;
    let goal = OnTeam {
        task: None,
        ..about("working")
    };
    rig.plugin.team_action(goal, wish(TALK));
    let tab = rig.ruvi.take("tab/open", &json!({ "tab": 1 })).await;
    assert_eq!(tab["title"], "Project chat");
    rig.ruvi.take("ui/input/open", &json!({ "input": 8 })).await;
    let line = until(&mut rig, "ui/input/subject").await;
    assert_eq!(
        (&line["input"], &line["subject"]["id"]),
        (&json!(8), &json!("goal-1"))
    );
    assert_eq!(line["subject"]["text"], "More languages");
}
