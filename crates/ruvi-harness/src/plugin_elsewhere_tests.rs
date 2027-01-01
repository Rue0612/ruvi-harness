//! What the user does about an agent that is in another Ruvi.

use super::tests::initialize;
use super::*;
use crate::agents_map_cards::{MODEL, NEW, OPEN};
use crate::test_daemon::{Ruvi, fake};

const FLOW: u64 = 4;

/// Two Ruvis with one plugin directory, and a service for both that doesn't
/// matter: each project's own Ruvi speaks for it.
#[tokio::test]
async fn it_says_where_the_agent_is_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let agent = json!({ "id": "c-1", "backend": "claude", "repoRoot": "/q", "worktree": "/wt",
        "state": "waiting", "task": "t", "now": "Bash: ls" });
    fake(
        dir.path(),
        &[("agent/list", json!({ "agents": [agent], "seen": 1 }))],
    );
    let mut rigs = Vec::new();
    for project in ["/p", "/q"] {
        let mut ruvi = Ruvi::new();
        let mut plugin = Plugin::new(ruvi.host.clone());
        initialize(
            &mut plugin,
            &["ui", "listen-local"],
            dir.path(),
            &json!(project),
        );
        ruvi.skip().await;
        plugin.handle(&json!({ "method": "initialized" }));
        rigs.push((plugin, ruvi));
    }
    let (other, _) = rigs.pop().unwrap();
    let (mut plugin, mut ruvi) = rigs.pop().unwrap();
    let sent = ruvi.take(methods::UI_PENDING, &Value::Null).await;
    let item = &sent["items"][0];
    assert_eq!(item["place"], "q · c-1");

    let where_it_is = "c-1 waits in the Ruvi of `q`: answer it there";
    let choose = |map: bool| json!({ "method": methods::UI_PENDING_OPEN, "params": { "id": item["id"], "map": map } });
    plugin.handle(&choose(false));
    let said = ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
    assert_eq!(said["message"], where_it_is);

    plugin.handle(&choose(true));
    let map = ruvi
        .take(methods::UI_FLOW_OPEN, &json!({ "flow": FLOW }))
        .await;
    let mut nodes = map["nodes"].as_array().unwrap().iter();
    let card = nodes
        .find(|node| node["card"]["lines"][0][0]["text"] == "c-1")
        .unwrap();
    let went = ruvi.take(methods::UI_FLOW_FOCUS, &Value::Null).await;
    assert_eq!(went, json!({ "flow": FLOW, "node": card["id"] }));

    // Ruvi has no key for these on the card. Sent anyway, they do nothing.
    for action in [MODEL, NEW, OPEN] {
        let params = json!({ "flow": FLOW, "node": card["id"], "action": action });
        plugin.handle(&json!({ "method": "ui/flow/action", "params": params }));
    }
    let said = ruvi.take(methods::UI_NOTIFY, &Value::Null).await;
    assert_eq!(said["message"], where_it_is);
    assert!(ruvi.is_quiet());

    // The folder goes with its Ruvi, maybe with the user in it.
    let close = |plugin: &Plugin| plugin.session.as_ref().unwrap().others.close();
    close(&other);
    let none = Value::Null;
    let mut said = std::collections::HashMap::new();
    for _ in 0..3 {
        let (method, params) = ruvi.next(&none).await;
        said.insert(method, params);
    }
    let of = |method: &str| &said[method];
    let gone = &of(methods::UI_FLOW_UPDATE)["removeNodes"];
    assert_eq!(*gone, json!([card["id"]]));
    assert_eq!(of(methods::UI_NOTIFY)["message"], "The Ruvi of `q` closed");
    assert_eq!(of(methods::UI_PENDING)["items"], json!([]));
    close(&plugin);
}
