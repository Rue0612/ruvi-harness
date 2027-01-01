use ruvi_harnessd::allowed::request_tool::TOOL_REQUEST_ACCESS;
use ruvi_harnessd::project_chat::PROJECT_CHAT;
use serde_json::json;

use std::collections::HashSet;

use super::*;

const ROOT: &str = "/p";

fn teams() -> Teams {
    let ask = |tool: &str, hash: &str| json!({ "tool": tool, "summary": "ls", "input": "{}", "hash": hash, "reason": "To see." });
    let access = |root: &str, id: &str, command: Option<&str>| json!({ "id": id, "repoRoot": root, "request": "r-1", "why": "Count", "command": command });
    let area =
        |id: &str, name: &str| json!({ "repoRoot": ROOT, "id": id, "name": name, "place": 1 });
    serde_json::from_value(json!({
        "areas": [area("core", "Core"), area("tui", "Screen")],
        "goals": [
            {
                "id": "g-1", "name": "Save", "repoRoot": ROOT, "state": "running", "done": 0,
                "areas": [{ "id": "core", "place": 1 }, { "id": "tui", "place": 1 }],
                "tasks": [
                    { "id": "steps", "goal": "g", "state": "needs_yes", "area": "core",
                      "agent": "c-4", "asks": [ask("Bash", "h1"), ask(TOOL_REQUEST_ACCESS, "h2")] },
                    { "id": "wide", "goal": "g", "state": "needs_yes", "area": "tui",
                      "agent": "c-12", "asks": [ask("Bash", "h1")] },
                    { "id": "undo", "goal": "g", "state": "needs_review", "area": "core", "agent": "c-5" },
                ],
            },
            { "id": "g-2", "name": "Marks", "repoRoot": ROOT, "state": "draft", "done": 0,
              "by": "c-3", "hash": "h", "pageHash": "p", "areas": [{ "id": "core", "place": 2 }],
              "tasks": [{ "id": "one", "goal": "g", "state": "draft" }] },
            { "id": "g-3", "name": "Other", "repoRoot": "/other", "state": "draft", "done": 0,
              "by": "c-3", "hash": "h", "pageHash": "p", "tasks": [] },
        ],
        "access": [
            access(ROOT, "c-4", None),
            access(ROOT, "c-1", Some("./gen.sh")),
            access("/other", "c-1", None),
        ],
    }))
    .unwrap()
}

fn opened() -> Vec<OpenedAgent> {
    let agent = |root: &str| {
        json!({ "id": "c-7", "repoRoot": root, "state": "waiting", "files": 0,
        "asks": [{ "tool": "Bash", "summary": "ls", "input": "{}", "hash": "h1" }] })
    };
    serde_json::from_value(json!([agent(ROOT), agent("/other")])).unwrap()
}

/// Two of the same call, one that only its chat takes, and one of another
/// project.
fn questions() -> Vec<Question> {
    let ask = || Ask {
        tool: "Bash".to_owned(),
        ..Ask::default()
    };
    let call = || About::Call {
        ask: ask(),
        until: Instant::now(),
    };
    let one = |number, root: &str, id: &str, about| Question {
        number,
        agent: (root.into(), id.to_owned()),
        about,
    };
    vec![
        one(1, ROOT, "c-1", call()),
        one(
            2,
            ROOT,
            "c-2",
            About::InChat("One agent is enough".to_owned()),
        ),
        one(3, "/other", "c-1", call()),
        one(4, ROOT, "c-1", call()),
    ]
}

/// What becomes a no by itself is first, and leads to its chat.
#[test]
fn what_open_chats_ask_is_here() {
    let all = all_in(None);
    let of_chats: Vec<_> = all
        .requests
        .iter()
        .map_while(|one| match &one.what {
            What::Call {
                answer: Takes::Chat { number, .. },
                ..
            } => Some((*number, &*one.place, one.goes.clone())),
            _ => None,
        })
        .collect();
    let chat = |id: &str| Goes::Chat((ROOT.into(), id.to_owned()));
    assert_eq!(of_chats, [(1, "c-1", chat("c-1")), (4, "c-1", chat("c-1"))]);
    assert_ne!(all.requests[0].id, all.requests[1].id);
    assert_eq!(all.goes(&all.requests[1].id), Some(chat("c-1")));

    let text = "One agent is enough";
    let line = all.opens.iter().find(|one| one.text == text).unwrap();
    assert_eq!((line.label, &line.goes), (CHAT, &chat("c-2")));

    // No team has these agents.
    let of_team = all_in(Some("core"));
    assert!(of_team.opens.iter().all(|one| one.text != text));
    let calls = of_team.requests.iter();
    assert!(calls.into_iter().all(|one| one.goes == Goes::Pending));
}

fn all_in(team: Option<&str>) -> Everything {
    let reviews: Vec<ToReview> =
        serde_json::from_value(json!([{ "id": "c-9", "title": "Fix it" }])).unwrap();
    let owes =
        |root: &str, id: &str, what: &str| ((PathBuf::from(root), id.to_owned()), what.to_owned());
    let chats = [
        owes(ROOT, "c-2", "send your reasons"),
        // Its task says it already.
        owes(ROOT, "c-5", "review 3"),
        owes("/other", "c-2", "send your reasons"),
    ];
    let from = Sources {
        teams: &teams(),
        opened: &opened(),
        reviews: &reviews,
        chats: &chats,
        questions: &questions(),
    };
    let scope = Scope {
        root: ROOT.into(),
        team: team.map(str::to_owned),
    };
    everything(&from, &scope)
}

/// Why it is asked, or the command that changed.
fn said(one: &Request) -> &str {
    match &one.what {
        What::Call { ask, .. } => &ask.reason,
        What::Access(access) => access.command.as_deref().unwrap_or(&access.why),
    }
}

fn lines(all: &Everything) -> Vec<(&str, &str, &str)> {
    let all = all.opens.iter();
    all.map(|one| (one.label, &*one.text, &*one.place))
        .collect()
}

/// The user knows it by its title, not by its id.
#[test]
fn the_projects_chat_is_named() {
    let chat = (PathBuf::from(ROOT), PROJECT_CHAT.to_owned());
    assert_eq!(place(&teams(), &chat), "Project chat");
}

#[test]
fn a_project_has_all_its_requests_and_all_that_opens() {
    let all = all_in(None);
    let requests: Vec<_> = all
        .requests
        .iter()
        .filter_map(|one| {
            let What::Call {
                answer: Takes::Daemon(method, names),
                ..
            } = &one.what
            else {
                return None;
            };
            Some((&*one.agent, &*one.place, *method, names.clone()))
        })
        .collect();
    assert_eq!(
        requests,
        [
            (
                "c-4",
                "Core · c-4 · steps",
                "team/allow",
                json!({ "goal": "g-1", "task": "steps" })
            ),
            (
                "c-12",
                "Screen · c-12 · wide",
                "team/allow",
                json!({ "goal": "g-1", "task": "wide" })
            ),
            (
                "c-7",
                "c-7",
                "agent/allow",
                json!({ "repoPath": ROOT, "id": "c-7" })
            ),
        ]
    );
    let reasons: Vec<_> = all.requests.iter().map(said).collect();
    assert_eq!(
        reasons,
        ["", "", "Count", "./gen.sh", "To see.", "To see.", ""]
    );
    let places: Vec<_> = all.requests.iter().map(|one| &*one.place).collect();
    assert_eq!(places[2..4], ["Core · c-4 · steps", "c-1"]);
    assert_eq!(
        lines(&all),
        [
            ("Review", "undo: its work to review", "Core · c-5"),
            ("Plan", "Marks: 1 task to approve", "Core"),
            ("Review", "Fix it", "c-9"),
            ("Chat", "One agent is enough", "c-2"),
            ("Chat", "send your reasons", "c-2"),
        ]
    );
}

#[test]
fn a_team_has_only_what_is_its_own() {
    let all = all_in(Some("tui"));
    let agents: Vec<_> = all.requests.iter().map(|one| &*one.agent).collect();
    assert_eq!(agents, ["c-12"]);
    assert_eq!(lines(&all), []);
    let all = all_in(Some("core"));
    let agents: Vec<_> = all.requests.iter().map(|one| &*one.agent).collect();
    assert_eq!(agents, ["c-4", "c-4"], "who asks for a command is first");
    let labels: Vec<_> = lines(&all).into_iter().map(|line| line.0).collect();
    assert_eq!(labels, ["Review", "Plan"]);
}

/// The same call of two agents, and a call that changed, are other requests.
#[test]
fn each_has_an_id_of_its_own() {
    let all = all_in(None);
    let ids = all.requests.iter().map(|one| &one.id);
    let ids: HashSet<_> = ids.chain(all.opens.iter().map(|one| &one.id)).collect();
    assert_eq!((ids.len(), all.requests.len(), all.len()), (12, 7, 12));
    let names = |one: &Request| match &one.what {
        What::Call {
            answer: Takes::Chat { number, .. },
            ..
        } => one.id.contains(&number.to_string()),
        What::Call { ask, .. } => one.id.contains(&ask.hash),
        What::Access(access) => one.id.contains(&access.request),
    };
    assert!(all.requests.iter().all(names));
}

#[test]
fn what_the_agent_wrote_cannot_hide_or_break_a_line() {
    let chats = [((ROOT.into(), "c-2".to_owned()), "a\n\u{202e}b".to_owned())];
    let from = Sources {
        teams: &teams(),
        opened: &[],
        reviews: &[],
        chats: &chats,
        questions: &[],
    };
    let scope = Scope {
        root: ROOT.into(),
        team: None,
    };
    let all = everything(&from, &scope);
    assert_eq!(all.opens.last().unwrap().text, r"a \u202eb");
}
