//! What Ruvi is told of a review's pull request.

use super::*;
use crate::chat::Target;
use crate::review::Plan;
use crate::review_proofs::problems_node;

fn work(of_team: bool) -> Work {
    Work {
        target: Target {
            socket: std::path::PathBuf::from("/nowhere.sock").into(),
            project_root: "/project".into(),
            id: "a-1".to_owned(),
        },
        base: "b".repeat(40),
        head: "h".repeat(40),
        plan: Plan::default(),
        title: Some("conserte o contador".to_owned()),
        of_team,
    }
}

fn nodes() -> Vec<Value> {
    let review = |file: &str| json!({ "kind": "review", "review": 5, "file": file });
    let mut lines = review("src/a.rs");
    (lines["line"], lines["endLine"]) = (json!(2), json!(4));
    vec![
        json!({ "id": "summary", "title": "Walkthrough", "target": { "kind": "none" } }),
        json!({ "id": "sym:a", "title": "save · L3–5", "target": lines, "tags": ["changed"] }),
        json!({ "id": "file:b", "title": "b.md", "target": review("b.md") }),
        json!({ "id": "sym:t", "title": "t", "target": review("t.rs"), "tags": [PROOFS_TAG] }),
        json!({ "id": "held", "title": "held.rs", "target": { "kind": "none" } }),
    ]
}

/// A line about a change or a test says where it is, so that Ruvi can leave
/// it out when the user rejects that change. Why a test could not run is only
/// for the user.
#[test]
fn the_text_has_the_agents_words_and_then_the_facts() {
    let gates = json!({ "id": GATES_NODE_ID, "title": "Checks", "body": "fmt: passed.",
        "target": { "kind": "none" }, "tags": [PROOFS_TAG] });
    let proof = json!({ "id": "sym:t", "title": "saves · Red→Green",
        "target": { "kind": "review", "review": 5, "file": "t.rs" }, "tags": [PROOFS_TAG] });
    let pull = Pull {
        title: Some("Save on exit".to_owned()),
        text: Some("Saves the file on exit.".to_owned()),
        tests: vec![
            proof,
            gates,
            problems_node(&["a test timed out".to_owned()]),
        ],
        ..Pull::default()
    };
    let expected = json!({
        "title": "Save on exit",
        "body": [
            { "text": "Saves the file on exit." },
            { "text": "## Changes" },
            { "text": "- `save` in `src/a.rs`, lines 3–5",
                "target": { "file": "src/a.rs", "line": 2, "endLine": 4 } },
            { "text": "- `b.md`", "target": { "file": "b.md" } },
            { "text": "## Checked with all of the proposed changes" },
            { "text": "- `saves · Red→Green`", "target": { "file": "t.rs" } },
            { "text": "- fmt: passed." },
        ],
    });
    assert_eq!(pull.wire(&work(false), &nodes()), expected);
}

/// Until the agent wrote its own, the title is what the user asked for.
#[test]
fn without_the_agents_title_the_chats_is_used() {
    let wire = Pull::default().wire(&work(false), &[]);
    assert_eq!(wire, json!({ "title": "conserte o contador", "body": [] }));
}

#[test]
fn the_work_of_a_team_is_never_offered() {
    let wire = Pull::default().wire(&work(true), &nodes());
    assert_eq!(wire, json!({ "offer": false }));
}

/// The agent's text and names can't tell anyone, close an issue or link.
#[test]
fn nothing_in_the_text_refers_to_others() {
    let pull = Pull {
        text: Some(
            "Closes #12, gh-13 and a/b#14.\n\n# Hi @rue: see https://x.example [a](b)".to_owned(),
        ),
        ..Pull::default()
    };
    let nodes = [json!({ "title": "a`@rue`", "target": { "kind": "review", "file": "a.rs" } })];
    let wire = pull.wire(&work(false), &nodes);
    assert_eq!(
        wire["body"][0]["text"],
        "Closes `#12,` `gh-13` and `a/b#14.` # Hi `@rue:` see `https://x.example` `[a](b)`"
    );
    assert_eq!(wire["body"][2]["text"], "- `a'@rue'` in `a.rs`");
}

/// Each of these would be a mention, an issue or a link on GitHub.
#[test]
fn other_ways_to_refer_are_code_too() {
    let words = [
        "&commat;rue",
        "&num;7",
        "&#64;rue",
        "www.x.example",
        "(WWW.x.example)",
    ];
    for word in words {
        assert_eq!(without_references(word), format!("`{word}`"));
    }
    let plain = "save && quit, R&D & more; awww";
    assert_eq!(without_references(plain), plain);
}

/// What the agent said of a change goes with its line, so that Ruvi leaves
/// out both when the user rejects the change.
#[test]
fn a_change_has_its_explanation() {
    let words = [
        ("sym:a", "Closes #12: saves the file.\n\n## Checked"),
        ("summary", "Of no change"),
        ("sym:t", "Of a test"),
    ];
    let pull = Pull {
        words: words.map(|(id, text)| (id.into(), text.into())).into(),
        ..Pull::default()
    };
    let wire = pull.wire(&work(false), &nodes());
    let expected = json!([
        { "text": "## Changes" },
        { "text": "- Closes `#12:` saves the file. ## Checked\n  `save` in `src/a.rs`, lines 3–5",
            "target": { "file": "src/a.rs", "line": 2, "endLine": 4 } },
        { "text": "- `b.md`", "target": { "file": "b.md" } },
    ]);
    assert_eq!(wire["body"], expected);
}

/// What the map calls a change is a place in a sentence here.
#[test]
fn a_place_is_in_words() {
    for (title, said) in [
        ("save · L3–5", "`save` in `a.rs`, lines 3–5"),
        ("save · L3–3", "`save` in `a.rs`, line 3"),
        ("a::b", "`a::b` in `a.rs`"),
        ("a.rs", "`a.rs`"),
        ("odd · L@rue", "`odd · L@rue` in `a.rs`"),
    ] {
        assert_eq!(place(title, "a.rs"), said);
    }
}

/// A text stays one paragraph: it opens no heading, list,
/// quote or line of its own, which would look like the harness's.
#[test]
fn a_text_opens_no_block() {
    for mark in [
        "##", "-", "*", "+", "---", "===", ">", "1.", "2)", "|", "~~~", "***",
    ] {
        let text = without_references(&format!("{mark} tests: passed."));
        assert_eq!(text, format!("`{mark}` tests: passed."));
    }
    for text in ["Saves it.", "\u{c9} salvo.", "3 files are saved."] {
        assert_eq!(without_references(text), text);
    }
}

/// What GitHub shows is the whole text.
#[test]
fn the_text_has_only_what_can_be_read() {
    let text = without_references(
        "Sa\u{200b}ves\u{202e} it\u{2060}.\u{e0041}\u{e007f}\n\u{200b} \u{26a0}\u{fe0f}",
    );
    assert_eq!(text, "Saves it. \u{26a0}");
    assert_eq!(without_references("\u{200b}@\u{200b}rue"), "`@rue`");
    assert_eq!(
        place("sa\u{200b}ve \u{b7} L3\u{2013}3", "a\u{202e}.rs"),
        "`save` in `a.rs`, line 3"
    );
}

/// GitHub would draw what is between two of them as a formula.
#[test]
fn a_formula_is_code() {
    let text = without_references("Costs $a b$ less");
    assert_eq!(text, "Costs `$a` `b$` less");
}
