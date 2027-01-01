//! What each card says.

use super::*;

fn keys(new_agent: &str) -> KeysConfig {
    KeysConfig {
        new_agent: new_agent.to_owned(),
        ..KeysConfig::default()
    }
}

/// The map without teams.
fn plain(
    running: &Running,
    needs: &HashMap<Agent, String>,
    own: Option<&Path>,
    new_key: &str,
) -> Cards {
    let plan = Plan::default();
    cards(running, &plan, needs, own, &keys(new_key))
}

fn agent(project: &str, id: &str, state: &str, task: Option<&str>, now: Option<&str>) -> Value {
    json!({ "id": id, "backend": "claude", "repoRoot": project,
        "worktree": format!("/wt/{id}"), "state": state, "task": task, "now": now })
}

fn running(agents: &[Value]) -> Running {
    serde_json::from_value(json!({ "agents": agents, "seen": 3 })).unwrap()
}

/// The words of a line or of the summary.
fn words(spans: &Value) -> String {
    let spans = spans.as_array().unwrap().iter();
    spans.map(|s| s["text"].as_str().unwrap()).collect()
}

fn lines(node: &Value) -> Vec<String> {
    let lines = node["card"]["lines"].as_array().unwrap();
    lines.iter().map(words).collect()
}

fn three() -> Running {
    running(&[
        agent("/p/words", "c-1", "idle", Some("Skip empty words"), None),
        agent(
            "/p/words",
            "c-2",
            "working",
            Some("Why slow?"),
            Some("Read: Read /wt/c-2/src/a.rs"),
        ),
        agent(
            "/p/words",
            "c-3",
            "waiting",
            Some("Test"),
            Some("Bash: cargo test"),
        ),
    ])
}

#[test]
fn each_card_says_what_its_agent_does() {
    let map = plain(&three(), &HashMap::new(), Some(Path::new("/p/words")), "n");
    let shown: Vec<_> = map.nodes.iter().map(lines).collect();
    assert_eq!(shown[1], ["c-1", "Turn ended"]);
    assert_eq!(shown[2], ["c-2", "Now: Read src/a.rs"]);
    assert_eq!(shown[3], ["c-3", "Needs you: Bash: cargo test"]);
    let titles: Vec<_> = map.nodes[1..].iter().map(|node| &node["title"]).collect();
    assert_eq!(titles, ["Skip empty words", "Why slow?", "Test"]);
    assert_eq!(words(&json!(map.summary)), "words", "Ruvi counts the rest");
    assert_eq!(map.first, Some(card_id("a", Path::new("/wt/c-3"))));
    assert_eq!(map.nodes[0]["title"], "words");
    assert_eq!(map.nodes[3]["card"]["style"], "warn");
    let waits: Vec<_> = map
        .nodes
        .iter()
        .map(|n| n["card"]["waits"] == true)
        .collect();
    assert_eq!(waits, [false, false, false, true], "which Ruvi counts");
    assert_eq!(map.nodes[1]["actions"][0]["id"], OPEN);
    assert_eq!(map.nodes[1]["actions"][1]["key"], "n");
}

/// A review open in this Ruvi waits for the user though the turn ended.
#[test]
fn what_this_ruvi_waits_for_counts_too_and_a_question_goes_first() {
    let owed = |id: &str| {
        (
            (PathBuf::from("/p/words"), id.to_owned()),
            "review 1".to_owned(),
        )
    };
    let needs = HashMap::from([owed("c-1"), owed("c-3")]);
    let map = plain(&three(), &needs, None, "n");
    assert_eq!(lines(&map.nodes[1])[1], "Needs you: review 1");
    assert_eq!(lines(&map.nodes[3])[1], "Needs you: Bash: cargo test");
    assert_eq!(map.first, Some(card_id("a", Path::new("/wt/c-1"))));
}

#[test]
fn projects_come_with_their_agents_and_this_one_first() {
    let list = running(&[
        agent("/p/a", "c-1", "working", None, None),
        agent("/p/b", "d-1", "idle", None, None),
    ]);
    let map = plain(&list, &HashMap::new(), Some(Path::new("/p/b")), "<C-n>");
    let titles: Vec<_> = map
        .nodes
        .iter()
        .map(|n| n["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["b", "d-1", "a", "c-1"]);
    let folders = [&map.nodes[0]["id"], &map.nodes[2]["id"]];
    assert_eq!(json!(map.map_folders), json!(folders));
    let of = |at: usize| &map.nodes[at]["card"]["map"];
    assert_eq!(of(2), of(3), "another project is a folder on its own map");
    assert!(of(0).is_null() && !of(2).is_null());
    assert_eq!(lines(&map.nodes[1])[0], "No message yet");
    let key = &map.nodes[0]["actions"][0]["key"];
    assert_eq!(*key, Value::Null, "Ruvi takes only a letter or digit");
}

#[test]
fn without_agents_the_project_offers_a_new_one() {
    let map = plain(
        &running(&[]),
        &HashMap::new(),
        Some(Path::new("/p/words")),
        "n",
    );
    assert_eq!(map.nodes.len(), 1);
    assert_eq!(map.nodes[0]["actions"][0]["id"], NEW);
    assert_eq!(map.first.as_deref(), map.nodes[0]["id"].as_str());
    assert_eq!(words(&json!(map.summary)), "words");
}

/// Ruvi refuses a map over its limits, so an agent's words never reach them.
#[test]
fn a_long_task_or_many_agents_stay_within_the_limits_of_ruvi() {
    let long = "x".repeat(200);
    let list: Vec<Value> = (0..520)
        .map(|n| agent("/p", &format!("c-{n}"), "working", Some(&long), Some(&long)))
        .collect();
    let map = plain(&running(&list), &HashMap::new(), None, "n");
    assert!(map.nodes.len() <= 512, "{}", map.nodes.len());
    let id = card_id("a", Path::new(&long));
    assert!(id.len() < 32, "{id}");
    assert!(words(&json!(map.summary)).contains(" not shown"));
    for text in map.nodes[1]["card"]["lines"].as_array().unwrap() {
        for span in text.as_array().unwrap() {
            assert!(span["text"].as_str().unwrap().chars().count() <= MAX_TEXT);
        }
    }
}

/// A card with an agent offers its model, naming the one it has.
#[test]
fn a_card_offers_to_change_its_model() {
    let mut listed = agent("/p/words", "c-1", "idle", None, None);
    listed["model"] = json!("sonnet");
    let map = plain(&running(&[listed]), &HashMap::new(), None, "n");
    let action = &map.nodes[1]["actions"][2];
    assert_eq!(
        action,
        &json!({ "id": MODEL, "label": "Change its model  sonnet", "key": "M" })
    );
}

/// Ruvi takes shorter texts in a card's menu than on the card, and refuses
/// the whole map for one that is longer.
#[test]
fn a_long_model_name_stays_within_what_a_menu_takes() {
    let mut listed = agent("/p", "c-1", "idle", None, None);
    listed["model"] = json!("m".repeat(60));
    let map = plain(&running(&[listed]), &HashMap::new(), None, "n");
    let label = map.nodes[1]["actions"][2]["label"].as_str().unwrap();
    assert!(label.starts_with("Change its model  mmm"), "{label}");
    assert_eq!(label.chars().count(), 48);
}
