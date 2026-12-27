//! What one Ruvi takes from another.

use serde_json::{Value, json};

use super::*;

fn message() -> Value {
    json!({
        "version": VERSION, "slot": 3, "project": "/p/words",
        "agents": [{ "id": "c-1", "state": "working", "task": "Do it", "now": null }],
        "pending": [{ "kind": "plan", "text": "One to approve", "place": "", "agent": null }],
    })
}

fn read(message: &Value) -> Option<Said> {
    Said::read(message.to_string().as_bytes())
}

#[test]
fn what_is_written_is_read_again() {
    let said = read(&message()).unwrap();
    assert_eq!(said.project.as_deref(), Some(Path::new("/p/words")));
    let line = said.line().unwrap();
    let end = line.iter().position(|byte| *byte == b'\n');
    assert_eq!(end, Some(line.len() - 1), "one line");
    assert_eq!(Said::read(&line), Some(said));
}

#[test]
fn what_it_does_not_know_is_refused() {
    for (key, value) in [
        ("version", json!(VERSION + 1)),
        ("slot", json!(MOST_RUVIS)),
        ("slot", json!(-1)),
        ("project", json!("words")),
        ("project", json!("/p/../words")),
        ("project", json!("/p/wo\u{202e}rds")),
        ("project", json!(format!("/{}", "a".repeat(MAX_PATH)))),
        ("ask", json!("agent/list")),
        (
            "agents",
            json!([{ "id": "", "state": "idle", "task": null, "now": null }]),
        ),
        (
            "agents",
            json!([{ "id": "c", "state": "gone", "task": null, "now": null }]),
        ),
    ] {
        let mut message = message();
        message[key] = value.clone();
        assert_eq!(read(&message), None, "{key}: {value}");
    }
    assert_eq!(Said::read(b"[]"), None);
}

/// It is drawn in this Ruvi, so it may neither hide nor move anything.
#[test]
fn its_words_are_cleaned_and_cut() {
    let mut message = message();
    let long = "é".repeat(MAX_WORDS + 9);
    message["agents"][0]["now"] = json!("a\u{1b}[2J\nb\u{202e}c");
    message["agents"][0]["task"] = json!(long);
    message["agents"][0]["id"] = json!(long);
    message["pending"][0]["text"] = json!("x\ty");
    let said = read(&message).unwrap();
    let agent = &said.agents[0];
    assert_eq!(agent.now.as_deref(), Some("a [2J b c"));
    assert!(agent.task.as_ref().unwrap().chars().count() <= MAX_WORDS);
    assert!(agent.id.chars().count() <= MAX_NAME);
    assert_eq!(said.pending[0].text, "x y");
}

#[test]
fn it_says_a_bounded_number_of_things() {
    let mut message = message();
    message["agents"] = json!(vec![message["agents"][0].clone(); MOST_THINGS + 1]);
    message["pending"] = json!(vec![message["pending"][0].clone(); MOST_THINGS + 1]);
    let said = read(&message).unwrap();
    assert_eq!(
        (said.agents.len(), said.pending.len()),
        (MOST_THINGS, MOST_THINGS)
    );
}

/// The longest thing a Ruvi may say has room in a message.
#[test]
fn the_most_it_can_say_fits() {
    // A quote takes two bytes in JSON, and this one four in UTF-8.
    let words = "\u{10348}".repeat(MAX_WORDS);
    let mut message = message();
    let agent = json!({ "id": words, "state": "idle", "task": words, "now": words });
    let waits = json!({ "kind": words, "text": words, "place": words, "agent": words });
    message["agents"] = json!(vec![agent; MOST_THINGS]);
    message["pending"] = json!(vec![waits; MOST_THINGS]);
    let line = read(&message).unwrap().line().unwrap();
    assert!(line.len() <= MAX_MESSAGE, "{}", line.len());
}

fn said(project: &str, agents: &[(&str, State)], pending: &[&str]) -> Said {
    let agents = agents.iter().map(|(id, state)| Agent {
        id: (*id).to_owned(),
        state: *state,
        task: None,
        now: None,
    });
    let pending = pending.iter().map(|text| Waits {
        kind: "review".to_owned(),
        text: (*text).to_owned(),
        place: String::new(),
        agent: None,
    });
    Said {
        project: Some(project.into()),
        agents: agents.collect(),
        pending: pending.collect(),
        ..Said::default()
    }
}

/// Two windows of one project have the same agents, and each its own chats.
#[test]
fn a_project_open_twice_counts_once() {
    let heard = [
        said(
            "/b",
            &[("c-1", State::Working), ("c-2", State::Idle)],
            &["x"],
        ),
        said("/own", &[("c-1", State::Waiting)], &["y"]),
        said("/a", &[], &[]),
        said(
            "/b",
            &[("c-1", State::Waiting), ("c-2", State::Idle)],
            &["x", "z"],
        ),
        Said::default(),
    ];
    let projects = by_project(&heard, Some(Path::new("/own")));
    let roots: Vec<_> = projects.keys().map(PathBuf::as_path).collect();
    assert_eq!(roots, [Path::new("/a"), Path::new("/b")]);
    let there = &projects[Path::new("/b")];
    let agents: Vec<_> = there.agents.iter().map(|a| (&*a.id, a.state)).collect();
    assert_eq!(agents, [("c-1", State::Waiting), ("c-2", State::Idle)]);
    let texts: Vec<_> = there.pending.iter().map(|w| &*w.text).collect();
    assert_eq!(texts, ["x", "z"]);
}
