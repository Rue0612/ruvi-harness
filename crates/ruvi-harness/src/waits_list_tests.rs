use ruvi_harnessd::allowed::request_tool::TOOL_REQUEST_ACCESS;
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
    };
    let scope = Scope {
        root: ROOT.into(),
        team: team.map(str::to_owned),
    };
    everything(&from, &scope)
}

fn lines(all: &Everything) -> Vec<(&str, &str, &str)> {
    let all = all.opens.iter();
    all.map(|one| (one.label, &*one.text, &*one.place))
        .collect()
}

#[test]
fn a_project_has_all_its_requests_and_all_that_opens() {
    let all = all_in(None);
    let requests: Vec<_> = all
        .requests
        .iter()
        .map(|one| (&*one.agent, &*one.place, one.answer.0, one.answer.1.clone()))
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
    assert_eq!(all.requests[0].ask.reason, "To see.");
    assert_eq!(all.requests[2].ask.reason, "");
    assert_eq!(
        lines(&all),
        [
            ("Access", "Count", "Core · c-4 · steps"),
            ("Command", "./gen.sh", "c-1"),
            ("Review", "undo: its work to review", "Core · c-5"),
            ("Plan", "Marks: 1 task to approve", "Core"),
            ("Review", "Fix it", "c-9"),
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
    assert_eq!(agents, ["c-4"]);
    let labels: Vec<_> = lines(&all).into_iter().map(|line| line.0).collect();
    assert_eq!(labels, ["Access", "Review", "Plan"]);
}

/// The same call of two agents, and a call that changed, are other requests.
#[test]
fn each_has_an_id_of_its_own() {
    let all = all_in(None);
    let ids = all.requests.iter().map(|one| &one.id);
    let ids: HashSet<_> = ids.chain(all.opens.iter().map(|one| &one.id)).collect();
    assert_eq!((ids.len(), all.requests.len(), all.len()), (9, 3, 9));
    assert!(all.requests.iter().all(|one| one.id.contains("h1")));
}

#[test]
fn what_the_agent_wrote_cannot_hide_or_break_a_line() {
    let mut teams = teams();
    teams.access[0].why = "a\n\u{202e}b".to_owned();
    let from = Sources {
        teams: &teams,
        opened: &[],
        reviews: &[],
        chats: &[],
    };
    let scope = Scope {
        root: ROOT.into(),
        team: None,
    };
    assert_eq!(everything(&from, &scope).opens[0].text, r"a \u202eb");
}
