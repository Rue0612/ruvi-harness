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
    let all = listed(&teams, Path::new("/p"));
    let shown: Vec<_> = all
        .iter()
        .map(|(item, _)| (&*item.kind, &*item.text, &*item.place))
        .collect();
    let said = "Asks for access: a b";
    assert_eq!(shown, [(KIND, said, "Servers › c-5"), (KIND, said, "c-1")]);
    for (item, access) in &all {
        assert_eq!(find(&teams, &item.id).as_ref(), Some(access));
    }
    assert_eq!(find(&teams, "request-1"), None);
    let mut stopped = all[0].1.clone();
    stopped.command = Some("./gen.sh".to_owned());
    assert_eq!(text(&stopped), "Changed: ./gen.sh");
}
