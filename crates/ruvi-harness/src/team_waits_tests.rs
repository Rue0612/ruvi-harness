use ruvi_harnessd::socket::DEFAULT_SOCKET_NAME;
use ruvi_plugin_sdk::protocol::INVALID_PARAMS;
use serde_json::json;

use super::*;
use crate::agents_map_cards::Running;
use crate::other_ruvis::OtherRuvis;
use crate::other_ruvis_said::{self, Kind};
use crate::test_daemon::{Ruvi, fake};

fn running() -> Value {
    let task = |id: &str, state: &str, more: Value| {
        let mut task = json!({ "id": id, "goal": "g", "state": state, "area": "lsp" });
        for (key, value) in more.as_object().unwrap() {
            task[key] = value.clone();
        }
        task
    };
    let closed = json!([{ "agent": "c-1", "why": "limit" }, { "agent": "c-2", "why": "limit" }]);
    let ask =
        |hash: &str| json!({ "tool": "shell", "summary": "a\nb", "input": "{}", "hash": hash });
    json!({
        "agents": [],
        "seen": 1,
        "areas": [{ "repoRoot": "/p", "id": "lsp", "name": "Servers", "place": 1 }],
        "goals": [
            {
                "id": "g-1", "name": "Languages", "repoRoot": "/p", "state": "running", "done": 0,
                "areas": [{ "id": "lsp", "place": 1 }],
                "tasks": [
                    task("go", "needs_yes", json!({ "agent": "c-5", "asks": [ask("x"), ask("y")] })),
                    task("lua", "needs_review", json!({ "agent": "c-8" })),
                    task("java", "stuck", json!({ "closed": closed })),
                    task("c", "working", json!({ "agent": "c-9" })),
                ],
            },
            {
                "id": "g-2", "name": "Hints", "repoRoot": "/p", "state": "draft", "done": 0,
                "by": "c-3", "hash": "h", "pageHash": "p",
                "tasks": [task("one", "draft", json!({}))],
            },
            {
                "id": "g-3", "name": "Other", "repoRoot": "/other", "state": "draft", "done": 0,
                "by": "c-3", "hash": "h", "pageHash": "p", "tasks": [],
            },
        ],
    })
}

fn place(dir: &Path) -> Place {
    Place {
        root: Some("/p".into()),
        data_dir: dir.to_owned(),
        socket: dir.join(DEFAULT_SOCKET_NAME).into(),
        others: OtherRuvis::default(),
    }
}

#[test]
fn everything_the_teams_want_is_in_the_list() {
    let now: Running = serde_json::from_value(running()).unwrap();
    let all = list(&now.teams, Path::new("/p"));
    let shown: Vec<_> = all
        .iter()
        .map(|w| (&*w.item.kind, &*w.item.text, &*w.item.place))
        .collect();
    let agent = "Servers › c-5";
    assert_eq!(
        shown,
        [
            ("permission", "Allow shell? a b", agent),
            ("permission", "Allow shell? a b", agent),
            ("review", "lua: its work to review", "Servers › c-8"),
            ("stuck", "java: 2 agents gave up", "Servers"),
            ("plan", "Hints: 1 task to approve", ""),
        ]
    );
    let ids: HashSet<_> = all.iter().map(|w| &w.item.id).collect();
    assert_eq!(ids.len(), all.len(), "each call has its own");
}

/// Two goals that stopped for one plan are one question.
#[test]
fn a_plan_that_ran_out_is_asked_once() {
    let mut told = running();
    told["plans"] = json!([{ "agent": "claude", "name": "Claude", "renews": "at 15:24",
        "renewed": false, "reason": "r", "extraUsage": false, "answer": null,
        "goals": ["g-1", "g-3"] }]);
    let now: Running = serde_json::from_value(told.clone()).unwrap();
    let all = list(&now.teams, Path::new("/p"));
    assert_eq!(all[0].item.kind, "limit");
    let text = "Your Claude plan ran out: 2 goals wait";
    assert_eq!(all[0].item.text, text);
    assert_eq!(all.iter().filter(|w| w.plan.is_some()).count(), 1);
    let waits = TeamWaits::default();
    waits.lock().teams = now.teams.clone();
    let found = waits.find(&all[0].item.id).unwrap();
    let plan = found.plan.unwrap();
    assert_eq!(waits.goals_of(&plan), "Languages · Other");

    // Nothing to ask once the user answered, or when no team stopped.
    for (key, value) in [("answer", json!("wait")), ("goals", json!([]))] {
        let mut told = told.clone();
        told["plans"][0][key] = value;
        let now: Running = serde_json::from_value(told).unwrap();
        let all = list(&now.teams, Path::new("/p"));
        assert!(all.iter().all(|waits| waits.plan.is_none()));
    }
}

#[tokio::test]
async fn the_list_goes_once_and_not_to_an_older_ruvi() {
    let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
    fake(dir.path(), &[("agent/list", running())]);
    let waits = TeamWaits::default();
    let place = place(dir.path());
    let follow = waits
        .clone()
        .follow(ruvi.host.clone(), Chats::default(), place.clone(), true);
    let following = tokio::spawn(follow);
    let sent = ruvi.call().await;
    assert_eq!(sent["method"], methods::UI_PENDING);
    let items = sent["params"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 5);
    let id = items[1]["id"].as_str().unwrap();
    assert_eq!(waits.find(id).unwrap().hash.as_deref(), Some("y"));
    assert_eq!(waits.find("gone"), None);

    let old = json!({ "code": METHOD_NOT_FOUND, "message": "unknown" });
    ruvi.host
        .complete(&json!({ "id": sent["id"], "error": old }));
    while !waits.lock().old_ruvi {
        tokio::task::yield_now().await;
    }
    waits.lock().sent.clear();
    waits.show(&ruvi.host, &Chats::default(), &place).await;
    assert!(ruvi.is_quiet());
    following.abort();
}

/// Until Ruvi takes it, the list goes again with the next news.
#[tokio::test]
async fn a_refused_list_goes_again() {
    let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
    let (waits, place, chats) = (TeamWaits::default(), place(dir.path()), Chats::default());
    waits.lock().teams = serde_json::from_value::<Running>(running()).unwrap().teams;
    let no = json!({ "error": { "code": INVALID_PARAMS, "message": "no" } });
    let yes = json!({ "result": null });
    let mut sent = Vec::new();
    for answer in [no, yes] {
        let host = ruvi.host.clone();
        let show = waits.show(&host, &chats, &place);
        let answered = async {
            let call = ruvi.call().await;
            let mut answer = answer.clone();
            answer["id"] = call["id"].clone();
            host.complete(&answer);
            call
        };
        let answered = tokio::time::timeout(RETRY, answered);
        let (call, ()) = tokio::join!(answered, show);
        sent.push(call.expect("the list goes")["params"].clone());
    }
    assert_eq!(sent[0], sent[1]);
    waits.show(&ruvi.host, &chats, &place).await;
    assert!(ruvi.is_quiet(), "Ruvi has it now");
}

/// With teams off too: a list of another Ruvi's things, each with its place.
#[tokio::test]
async fn two_ruvis_list_what_waits_in_the_other() {
    let all = tempfile::tempdir().unwrap();
    let mut rigs = Vec::new();
    for (project, state) in [("/p", "idle"), ("/q", "waiting")] {
        let (dir, ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
        let agent = json!({ "id": "c-1", "repoRoot": project, "worktree": "/wt", "state": state,
            "task": "t", "now": "Bash: ls" });
        let mut answer = running();
        answer["agents"] = json!([agent]);
        fake(dir.path(), &[("agent/list", answer)]);
        let mut place = place(dir.path());
        place.root = Some(project.into());
        let chats = Chats::default();
        place.others = OtherRuvis::new(chats.news().clone());
        place.others.start(all.path()).unwrap();
        let (waits, others) = (TeamWaits::default(), place.others.clone());
        let follow = waits.clone().follow(ruvi.host.clone(), chats, place, false);
        rigs.push((waits, ruvi, others, tokio::spawn(follow), dir));
    }
    let sent = rigs[0].1.take(methods::UI_PENDING, &Value::Null).await;
    let sent = if sent["items"] == json!([]) {
        rigs[0].1.take(methods::UI_PENDING, &Value::Null).await
    } else {
        sent
    };
    let item = &sent["items"][0];
    assert_eq!(
        sent["items"].as_array().unwrap().len(),
        1,
        "no teams: {sent}"
    );
    assert_eq!(
        (&item["text"], &item["place"]),
        (&json!("Bash: ls"), &json!("q · c-1"))
    );
    let it = rigs[0]
        .0
        .find_elsewhere(item["id"].as_str().unwrap())
        .unwrap();
    assert!(it.to_string().contains("in the Ruvi of `q`"));
    assert_eq!(rigs[0].0.find(item["id"].as_str().unwrap()), None);

    // Its Ruvi closed: nobody can answer there.
    rigs[1].2.close();
    let sent = rigs[0].1.take(methods::UI_PENDING, &Value::Null).await;
    assert_eq!(sent["items"], json!([]));
    for (_, _, others, following, _) in rigs {
        others.close();
        following.abort();
    }
}

/// A plan that waits is of its goal, and the question about an AI is of none.
#[test]
fn the_others_hear_the_teams_of_this_project() {
    let dir = tempfile::tempdir().unwrap();
    let mut told = running();
    told["areas"][0]["id"] = json!("area-1");
    told["goals"][1]["id"] = json!("goal-2");
    told["plans"] = json!([{ "agent": "claude", "name": "Claude", "renews": "at 15:24",
        "renewed": false, "reason": "r", "extraUsage": false, "answer": null,
        "goals": ["goal-2"] }]);
    let (waits, chats) = (TeamWaits::default(), Chats::default());
    waits.lock().teams = serde_json::from_value::<Running>(told).unwrap().teams;
    let (here, there) = (place(dir.path()), OtherRuvis::new(chats.news().clone()));
    here.others.start(dir.path()).unwrap();
    there.start(dir.path()).unwrap();
    let all = list(&waits.lock().teams, Path::new("/p"));
    waits.tell_others(&all, &[], &[], &chats, &here);
    let heard = || there.projects(None).remove(Path::new("/p"));
    let start = std::time::Instant::now();
    let heard = loop {
        if let Some(heard) = heard() {
            break heard;
        }
        assert!(start.elapsed() < RETRY, "it is told");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(heard.teams[0].name, "Servers");
    let names: Vec<_> = heard.goals.iter().map(|goal| &*goal.name).collect();
    assert_eq!(names, ["Languages", "Hints"], "not that of `/other`");
    let goal = |kind: Kind| {
        let mut pending = heard.pending.iter();
        pending.find(|w| w.kind == kind).unwrap().goal.as_deref()
    };
    assert_eq!(
        (goal(Kind::Plan), goal(Kind::Limit)),
        (Some("goal-2"), None)
    );
    here.others.close();
    there.close();
}

/// Another Ruvi's news doesn't wait for the next look at a daemon that isn't
/// there.
#[tokio::test]
async fn without_a_daemon_the_others_are_heard_at_once() {
    let (dir, mut ruvi, chats) = (tempfile::tempdir().unwrap(), Ruvi::new(), Chats::default());
    let mut here = place(dir.path());
    here.others = OtherRuvis::new(chats.news().clone());
    here.others.start(dir.path()).unwrap();
    let (waits, others) = (TeamWaits::default(), here.others.clone());
    let following = tokio::spawn(waits.follow(ruvi.host.clone(), chats, here, false));
    // The first look has failed by now.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let there = OtherRuvis::default();
    let one = other_ruvis_said::Waits {
        kind: Kind::Plan,
        text: "One to approve".to_owned(),
        place: String::new(),
        agent: None,
        goal: None,
    };
    there.say(other_ruvis_said::Said::new(
        Some(Path::new("/q")),
        other_ruvis_said::There {
            pending: vec![one],
            ..Default::default()
        },
    ));
    there.start(dir.path()).unwrap();
    let sent = ruvi.take(methods::UI_PENDING, &Value::Null);
    let sent = tokio::time::timeout(RETRY / 2, sent).await.unwrap();
    assert_eq!(sent["items"][0]["place"], "q");
    there.close();
    others.close();
    following.abort();
}

/// Without this project's teams nobody knows which offers are answered.
#[tokio::test]
async fn a_team_that_another_project_shares_waits_until_it_is_joined() {
    let (dir, mut ruvi, chats) = (tempfile::tempdir().unwrap(), Ruvi::new(), Chats::default());
    let mut here = place(dir.path());
    here.others = OtherRuvis::new(chats.news().clone());
    here.others.start(dir.path()).unwrap();
    let there = OtherRuvis::default();
    let team = other_ruvis_said::Team {
        id: "area-7".to_owned(),
        name: "Code map".to_owned(),
        with: Some(ruvi_harnessd::Partner {
            project: ruvi_harnessd::worktrees::project_key(Path::new("/p")),
            team: None,
        }),
    };
    there.say(other_ruvis_said::Said::new(
        Some(Path::new("/q")),
        other_ruvis_said::There {
            teams: vec![team],
            ..Default::default()
        },
    ));
    there.start(dir.path()).unwrap();
    let start = std::time::Instant::now();
    while here.others.projects(None).is_empty() {
        assert!(start.elapsed() < RETRY, "it is told");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let waits = TeamWaits::default();
    assert_eq!(waits.offers(here.root.as_deref(), &here), []);
    waits.lock().told = Known::Agents;
    assert_eq!(
        waits.offers(here.root.as_deref(), &here),
        [],
        "teams are off"
    );
    waits.lock().told = Known::Teams;
    let (one, host, chats, at) = (waits.clone(), ruvi.host.clone(), chats, here.clone());
    let show = tokio::spawn(async move { one.show(&host, &chats, &at).await });
    let sent = ruvi.take(methods::UI_PENDING, &Value::Null).await;
    show.await.unwrap();
    let item = &sent["items"][0];
    assert_eq!(
        (&item["kind"], &item["text"], &item["place"]),
        (
            &json!("team"),
            &json!("Code map: share this team?"),
            &json!("q")
        )
    );
    let offer = waits.find_offer(item["id"].as_str().unwrap()).unwrap();
    assert_eq!(offer.team, "Code map");

    let joined = json!([{ "repoRoot": "/p", "id": "area-1", "name": "Map", "place": 1,
        "with": offer.with }]);
    waits.lock().teams.areas = serde_json::from_value(joined).unwrap();
    assert_eq!(waits.offers(here.root.as_deref(), &here), []);
    there.close();
    here.others.close();
}
