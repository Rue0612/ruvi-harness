use serde_json::json;

use super::*;
use crate::agents_map_cards::Running;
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

#[test]
fn everything_the_teams_want_is_in_the_list() {
    let now: Running = serde_json::from_value(running()).unwrap();
    let all = list(&now.teams, Path::new("/p"), &Chats::default());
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

#[tokio::test]
async fn the_list_goes_once_and_not_to_an_older_ruvi() {
    let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
    fake(dir.path(), &[("agent/list", running())]);
    let waits = TeamWaits::default();
    let socket = dir.path().join(ruvi_harnessd::socket::DEFAULT_SOCKET_NAME);
    let follow = waits.clone().follow(
        ruvi.host.clone(),
        Chats::default(),
        "/p".into(),
        socket.into(),
    );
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
    waits
        .show(&ruvi.host, &Chats::default(), Path::new("/p"))
        .await;
    assert!(ruvi.is_quiet());
    following.abort();
}
