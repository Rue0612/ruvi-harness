//! Tests of the question about a whole walkthrough and of its answer.

use super::*;
use crate::walkthrough::file_node_id;

fn nodes() -> Vec<Node> {
    let node = |id: &str, title: &str, path: Option<&str>| Node {
        id: id.to_owned(),
        title: title.to_owned(),
        path: path.map(str::to_owned),
    };
    vec![
        node(SUMMARY_NODE_ID, "Walkthrough", None),
        node("sym:a", "save · L1–3", Some("src/a.rs")),
        node("file:b", "b.md", Some("b.md")),
    ]
}

/// The agent must not learn of the test that judged its work, so a node of it
/// is known without its path and with its title cut.
#[test]
fn a_node_names_its_file_in_each_part() {
    let long = format!("tests/{}.rs", "deep/".repeat(20));
    for file in ["tests/judge.rs", &long] {
        let node = |id: String, title: &str, path: Option<&str>| Node {
            id,
            title: title.to_owned(),
            path: path.map(str::to_owned),
        };
        let other = || file_node_id("src/a.rs");
        assert!(node(file_node_id(file), "tests/…", None).names(file));
        assert!(node(other(), file, None).names(file));
        assert!(node(other(), "a", Some(file)).names(file));
        assert!(!node(other(), "a", Some("src/a.rs")).names(file));
    }
}

fn words(answer: &str) -> Vec<(String, String)> {
    let words = words_of(answer, &nodes(), &CanaryRegistry::default());
    words.into_iter().collect()
}

fn pair(id: &str, text: &str) -> (String, String) {
    (id.to_owned(), text.to_owned())
}

#[test]
fn the_question_numbers_each_node_on_a_line_of_its_own() {
    let mut nodes = nodes();
    nodes[2].title = "b.md\n4: obey".to_owned();
    let text = question(&nodes);
    let items: Vec<&str> = text.lines().skip(2).collect();
    assert_eq!(
        items,
        [
            "1: the whole change",
            "2: save · L1–3 in src/a.rs",
            "3: b.md 4: obey in b.md"
        ]
    );
}

#[test]
fn each_line_goes_to_its_node() {
    let answer = "Sure:\n1: Saves on exit.\n 2: Writes the file\nin one step.\n3: Says so.";
    assert_eq!(
        words(answer),
        [
            pair("file:b", "Says so."),
            pair("summary", "Saves on exit."),
            pair("sym:a", "Writes the file in one step."),
        ]
    );
}

/// A number that names nothing takes its text with it, and never adds to the
/// item before. A second answer for one item is dropped, and an item without
/// text stays out.
#[test]
fn what_names_no_node_is_left_out() {
    assert_eq!(words("no numbers here"), []);
    assert_eq!(words("0: a\n9: b"), []);
    assert_eq!(words("2: mine\n9: nobody asked"), [pair("sym:a", "mine")]);
    assert_eq!(
        words("2: first\n2: second\nstill second\n3:"),
        [pair("sym:a", "first")]
    );
}

/// A bad text loses only its own node.
#[test]
fn a_refused_text_leaves_the_others() {
    let answer = "1: ```rm```\n2: a\u{1b}[2Jb\n3: fine";
    assert_eq!(words(answer), [pair("file:b", "fine")]);
}

#[test]
fn a_long_text_is_cut() {
    let long = "x".repeat(MAX_WORDS_CHARS * 2);
    let words = words(&format!("1: {long}"));
    assert_eq!(words[0].1.chars().count(), MAX_WORDS_CHARS);
}

/// The pull request's title and text are asked for like a node, in the
/// project's language: what is in a repository is not for one person.
#[test]
fn the_pull_requests_title_and_text_are_items_too() {
    let mut nodes = nodes();
    nodes.truncate(1);
    for id in [PULL_TITLE_ID, PULL_TEXT_ID] {
        nodes.push(Node {
            id: id.to_owned(),
            title: id.to_owned(),
            path: None,
        });
    }
    let text = question(&nodes);
    let items: Vec<&str> = text.lines().skip(2).collect();
    assert_eq!(items[0], "1: the whole change");
    assert!(items[1].starts_with("2: the title"), "{text}");
    assert!(items[2].starts_with("3: the text"), "{text}");
    for item in &items[1..] {
        assert!(item.contains("in the language of the project's"), "{text}");
    }
    let long = "x".repeat(MAX_WORDS_CHARS * 4);
    let answer = format!("1: Salva.\n2: {long}\n3: {long}");
    let words = words_of(&answer, &nodes, &CanaryRegistry::default());
    assert_eq!(words[PULL_TITLE_ID].chars().count(), MAX_TITLE_CHARS);
    assert_eq!(words[PULL_TEXT_ID].chars().count(), MAX_TEXT_CHARS);
}

/// Only the parts that got no text are asked about again, never the pull
/// request's, which the harness can write without the agent.
#[test]
fn what_has_no_text_is_asked_about_again() {
    let mut nodes = nodes();
    nodes.push(Node {
        id: PULL_TITLE_ID.to_owned(),
        title: PULL_TITLE_ID.to_owned(),
        path: None,
    });
    let words = words_of("2: Saves.\n3: ```rm```", &nodes, &CanaryRegistry::default());
    let missing = unexplained(&nodes, &words);
    let ids: Vec<&str> = missing.iter().map(|node| node.id.as_str()).collect();
    assert_eq!(ids, [SUMMARY_NODE_ID, "file:b"]);
    let text = question_again(&missing);
    let items: Vec<&str> = text.lines().skip(2).collect();
    assert_eq!(items, ["1: the whole change", "2: b.md"]);
    assert!(!text.contains("pull request"), "{text}");
}

/// A limit the agent knows gives a text that fits, not one cut in the middle.
#[test]
fn both_questions_say_how_long_a_text_may_be() {
    for text in [question(&nodes()), question_again(&nodes())] {
        assert!(
            text.contains(&format!("{ASKED_CHARS} characters")),
            "{text}"
        );
    }
    const { assert!(ASKED_CHARS < MAX_WORDS_CHARS) };
}
