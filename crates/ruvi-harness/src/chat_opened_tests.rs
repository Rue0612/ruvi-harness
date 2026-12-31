//! What a line says of an agent, from what the daemon tells.

use serde_json::{Value, json};

use super::*;

fn known(agents: &Value) -> OpenedHere {
    let known = OpenedAgents::default();
    known.set(serde_json::from_value(agents.clone()).unwrap());
    known.of(Path::new("/p"))
}

#[test]
fn each_state_has_its_words() {
    for (state, files, shows, note, open) in [
        ("working", 0, "working", "working", OPEN_CHAT),
        ("waiting", 0, "waiting", "needs you", OPEN_CHAT),
        ("done", 2, "done", "review ready", OPEN_REVIEW),
        ("done", 0, "done", "finished", OPEN_CHAT),
        ("failed", 2, "failed", "failed", OPEN_CHAT),
        ("stopped", 0, "stopped", "stopped", OPEN_CHAT),
    ] {
        let agents = known(&json!([{ "id": "a-1", "repoRoot": "/p", "title": "t",
            "state": state, "files": files }]));
        let task = json!({ "state": shows, "name": "a-1", "note": note, "open": open });
        assert_eq!(json!(agents.task("a-1")), task);
        assert_eq!(agents.has_review("a-1"), open == OPEN_REVIEW);
        assert_eq!(
            agents.has_ended("a-1"),
            shows != "working" && shows != "waiting"
        );
    }
}

#[test]
fn an_agent_of_another_project_is_another_one() {
    let agents = known(&json!([{ "id": "a-1", "repoRoot": "/other", "title": "t",
        "state": "done", "files": 1 }]));
    assert!(!agents.has("a-1"));
    assert_eq!(agents.task("a-1").note, DELETED);
    let unknown = OpenedAgents::default().of(Path::new("/p")).task("a-1");
    assert_eq!(unknown.note, "", "the daemon said nothing yet");
}
