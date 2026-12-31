use serde_json::json;

use super::*;

#[test]
fn each_request_of_the_project_is_listed_and_found() {
    let access = |root: &str, agent: &str| json!({ "id": agent, "repoRoot": root, "request": "request-1", "why": "a\nb" });
    let teams: Teams = serde_json::from_value(json!({
        "areas": [{ "repoRoot": "/p", "id": "lsp", "name": "Servers", "place": 1 }],
        "goals": [{
            "id": "g-1", "name": "Languages", "repoRoot": "/p", "state": "running", "done": 0,
            "areas": [{ "id": "lsp", "place": 1 }],
            "tasks": [{ "id": "go", "goal": "g", "state": "working", "agent": "c-5" }],
        }],
        "access": [access("/p", "c-5"), access("/p", "c-1"), access("/other", "c-1")],
    }))
    .unwrap();
    let opened = OpenedAgents::default();
    opened.set(
        serde_json::from_value(json!([
            { "id": "c-7", "repoRoot": "/p", "state": "waiting", "files": 0,
                "asks": [{ "tool": "Bash", "summary": "ls", "input": "{}", "hash": "h" }] },
            { "id": "c-8", "repoRoot": "/other", "state": "waiting", "files": 0,
                "asks": [{ "tool": "Bash", "hash": "h" }] },
        ]))
        .unwrap(),
    );
    let all = listed(&teams, &opened, Path::new("/p"));
    let shown: Vec<_> = all
        .iter()
        .map(|(item, _)| (&*item.kind, &*item.text, &*item.place))
        .collect();
    let said = "Asks for access: a b";
    let call = (KIND, "Allow Bash? ls", "c-7");
    assert_eq!(
        shown,
        [(KIND, said, "Servers › c-5"), (KIND, said, "c-1"), call]
    );
    let about: Vec<_> = all
        .iter()
        .map(|(_, asks)| (&*asks.agent.1, &*asks.about))
        .collect();
    assert_eq!(
        about,
        [("c-5", "request-1"), ("c-1", "request-1"), ("c-7", "h")]
    );
    assert_ne!(all[0].0.id, all[1].0.id);
    let mut stopped = teams.access[0].clone();
    stopped.command = Some("./gen.sh".to_owned());
    assert_eq!(text(&stopped), "Changed: ./gen.sh");
}
