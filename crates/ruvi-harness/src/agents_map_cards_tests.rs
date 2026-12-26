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
    cards(running, needs, own, &keys(new_key), &mut Places::default())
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

fn action_ids(node: &Value) -> Vec<&str> {
    node["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap())
        .collect()
}

#[test]
fn each_card_says_what_its_agent_does() {
    let map = plain(&three(), &HashMap::new(), Some(Path::new("/p/words")), "n");
    let shown: Vec<_> = map.nodes.iter().map(lines).collect();
    assert_eq!(shown[0], ["3 agents", "1 waiting for you"]);
    assert_eq!(shown[1], ["Task: Skip empty words", "Turn ended"]);
    assert_eq!(shown[2], ["Task: Why slow?", "Now: Read src/a.rs"]);
    assert_eq!(shown[3], ["Task: Test", "Needs you: Bash: cargo test"]);
    let summary = words(&json!(map.summary));
    assert_eq!(summary, "3 agents · 1 working · 1 waiting for you · 1 idle");
    assert_eq!(map.first, Some(card_id("a", Path::new("/wt/c-3"))));
    assert_eq!(map.nodes[0]["title"], "words");
    assert_eq!(map.nodes[3]["card"]["style"], "warn");
    assert_eq!(action_ids(&map.nodes[1]), [OPEN, STOP, NEW]);
    assert_eq!(action_ids(&map.nodes[2]), [OPEN, CANCEL, STOP, NEW]);
    assert_eq!(action_ids(&map.nodes[3]), [OPEN, CANCEL, STOP, NEW]);
    assert_eq!(map.nodes[1]["actions"][1]["key"], "s");
    assert_eq!(map.nodes[1]["actions"][2]["key"], "n");
    assert_eq!(map.nodes[2]["actions"][1]["key"], "c");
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
    assert_eq!(lines(&map.nodes[0])[1], "2 waiting for you");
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
    assert_eq!(map.edges[1]["from"], map.nodes[2]["id"]);
    assert_eq!(map.edges[1]["to"], map.nodes[3]["id"]);
    assert_eq!(
        map.projects.get(map.nodes[0]["id"].as_str().unwrap()),
        Some(&PathBuf::from("/p/b"))
    );
    assert_eq!(
        map.projects.get(map.nodes[2]["id"].as_str().unwrap()),
        Some(&PathBuf::from("/p/a"))
    );
    let summary = words(&json!(map.summary));
    assert_eq!(summary, "2 projects · 2 agents · 1 working · 1 idle");
    assert_eq!(lines(&map.nodes[1])[0], "No message yet");
    assert_eq!(lines(&map.nodes[2])[1], "all working");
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
    assert_eq!(lines(&map.nodes[0]), ["no agents yet"]);
    assert_eq!(words(&json!(map.summary)), "0 agents");
}

/// Ruvi refuses a map over its limits, so an agent's words never reach them.
#[test]
fn a_long_task_or_many_agents_stay_within_the_limits_of_ruvi() {
    let long = "x".repeat(200);
    let list: Vec<Value> = (0..70)
        .map(|n| agent("/p", &format!("c-{n}"), "working", Some(&long), Some(&long)))
        .collect();
    let map = plain(&running(&list), &HashMap::new(), None, "n");
    assert_eq!(map.nodes.len(), MAX_CARDS);
    let id = card_id("a", Path::new(&long));
    assert!(id.len() < 32, "{id}");
    assert!(words(&json!(map.summary)).ends_with(" · 7 not shown"));
    for text in map.nodes[1]["card"]["lines"].as_array().unwrap() {
        for span in text.as_array().unwrap() {
            assert!(span["text"].as_str().unwrap().chars().count() <= MAX_TEXT);
        }
    }
}

#[test]
fn blocked_agents_render_in_risk_style_and_take_priority() {
    let list = running(&[
        agent(
            "/p/words",
            "c-1",
            "waiting",
            Some("Ask"),
            Some("Bash: test"),
        ),
        agent(
            "/p/words",
            "c-2",
            "blocked",
            Some("Fetch data"),
            Some("Stopped by egress kill-switch"),
        ),
    ]);
    let needs = HashMap::from([(
        (PathBuf::from("/p/words"), "c-2".to_owned()),
        "a turn failed".to_owned(),
    )]);
    let map = plain(&list, &needs, Some(Path::new("/p/words")), "n");
    assert_eq!(lines(&map.nodes[0]), ["2 agents", "1 blocked"]);
    assert_eq!(map.nodes[2]["card"]["style"], "risk");
    assert_eq!(map.nodes[2]["card"]["status"]["text"], "blocked");
    assert_eq!(map.nodes[2]["card"]["status"]["style"], "risk");
    assert_eq!(
        lines(&map.nodes[2]),
        ["Task: Fetch data", "Stopped by egress kill-switch"]
    );
    assert_eq!(action_ids(&map.nodes[2]), [OPEN, STOP, NEW]);
    assert_eq!(
        words(&json!(map.summary)),
        "2 agents · 1 waiting for you · 1 blocked"
    );
    assert_eq!(map.first, Some(card_id("a", Path::new("/wt/c-2"))));
}
