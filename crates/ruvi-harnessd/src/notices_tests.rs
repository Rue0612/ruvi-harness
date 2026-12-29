use std::path::Path;

use serde_json::json;

use super::*;
use crate::config::HarnessConfig;
use crate::supervisor::Supervisor;

fn with_teams(dir: &Path, teams: bool) -> Supervisor {
    let config = HarnessConfig {
        teams,
        ..HarnessConfig::default()
    };
    Supervisor::with_config(dir, config)
}

#[test]
fn a_choice_is_kept_and_the_others_stay() {
    let dir = tempfile::tempdir().unwrap();
    let sup = with_teams(dir.path(), true);
    let ask = |method: &str, params| {
        sup.handle_request(&json!({ "id": 1, "method": method, "params": params }))
            .unwrap()
    };
    let first = json!({ "needsYou": true, "plan": true, "done": true, "failing": 3 });
    assert_eq!(ask("notice/list", json!({}))["result"], first);
    ask("notice/set", json!({ "notice": "done", "on": false }));
    let set = ask("notice/set", json!({ "notice": "failing", "after": null }));
    let chosen = json!({ "needsYou": true, "plan": true, "done": false, "failing": null });
    assert_eq!(set["result"], chosen);

    let again = Notices::of(&SharedDir::new(dir.path())).get();
    assert_eq!(serde_json::to_value(again).unwrap(), chosen);
}

#[test]
fn a_choice_that_means_nothing_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let sup = with_teams(dir.path(), true);
    for bad in [
        json!({ "notice": "failing", "after": 0 }),
        json!({ "notice": "weather", "on": true }),
        json!({ "notice": "plan" }),
    ] {
        let request = json!({ "id": 1, "method": "notice/set", "params": bad });
        let answer = sup.handle_request(&request).unwrap();
        assert!(answer.get("error").is_some(), "{answer}");
    }
}

#[test]
fn without_teams_there_is_nothing_to_choose() {
    let dir = tempfile::tempdir().unwrap();
    let request = json!({ "id": 1, "method": "notice/list" });
    let answer = with_teams(dir.path(), false)
        .handle_request(&request)
        .unwrap();
    assert!(answer.get("error").is_some(), "{answer}");
}
