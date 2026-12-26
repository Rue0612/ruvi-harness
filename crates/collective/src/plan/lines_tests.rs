use super::check::MAX_CONVENTIONS;
use super::{MAX_PLAN_BYTES, Plan};

/// Reads the example with `old` changed to `new`. A problem must be on the
/// line that has `marker`; one mistake may cause others elsewhere.
fn on_the_line_of(marker: &str, old: &str, new: &str) {
    assert!(Plan::EXAMPLE.contains(old), "{old}");
    let text = Plan::EXAMPLE.replacen(old, new, 1);
    let line = text.lines().position(|line| line.contains(marker));
    let line = line.unwrap_or_else(|| panic!("no {marker}")) + 1;
    let problems = Plan::read(&text).unwrap_err();
    assert!(
        problems.iter().any(|p| p.line == line),
        "{line}: {problems:?}"
    );
}

#[test]
fn a_good_text_is_the_plan() {
    let plan = Plan::read(Plan::EXAMPLE).unwrap();
    assert_eq!(plan, Plan::from_toml(Plan::EXAMPLE).unwrap());
}

#[test]
fn each_problem_is_on_its_line() {
    let view = "\"crates/ruvi-harness/src/chats_view.rs\"";
    let taken = "\"crates/ruvi-harnessd/src/supervisor_chats.rs\"";
    let test = "crates/ruvi-harness/src/chats_view_tokens_tests.rs";
    for (marker, old, new) in [
        ("owns = [\"crates/ruvi-harnessd", view, taken),
        ("id = \"show tokens\"", "\"show-tokens\"", "\"show tokens\""),
        (
            "id = \"save-tokens\" #2",
            "\"show-tokens\"",
            "\"save-tokens\" #2",
        ),
        (
            "goal = \"\"",
            "\"The list of saved chats shows how many tokens each chat used\"",
            "\"\"",
        ),
        (
            "needs = [\"Other",
            "needs = [\"ChatTokens\"]",
            "needs = [\"ChatTokens\", \"Other\"]",
        ),
        (
            "signature = ",
            "pub struct ChatTokens {",
            "/* hi */ pub struct ChatTokens {",
        ),
        ("file = \"src/view.rs\"", test, "src/view.rs"),
        (
            "name = \"other\"",
            "\"each_line_shows_the_tokens_of_its_chat\"",
            "\"other\"",
        ),
        ("size = \"tiny\"", "size = \"small\"", "size = \"tiny\""),
        (
            "colour = 1",
            "size = \"small\"",
            "size = \"small\"\ncolour = 1",
        ),
        ("owns = []", &format!("owns = [{view}]"), "owns = []"),
    ] {
        // One owns nothing on its own line: the task is what is wrong.
        let marker = if marker == "owns = []" {
            "id = \"show-tokens\""
        } else {
            marker
        };
        let marker = marker.replace("[\"Other", "[\"ChatTokens\", \"Other");
        on_the_line_of(&marker, old, new);
    }
}

#[test]
fn problems_come_in_the_order_of_the_lines() {
    let text = Plan::EXAMPLE
        .replace(
            "name = \"each_line_shows_the_tokens_of_its_chat\"",
            "name = \"other\"",
        )
        .replace(
            "name = \"a_chat_adds_up_the_tokens_of_its_turns\"",
            "name = \"another\"",
        );
    let lines: Vec<usize> = Plan::read(&text)
        .unwrap_err()
        .iter()
        .map(|p| p.line)
        .collect();
    assert_eq!(lines.len(), 2);
    assert!(lines.is_sorted() && lines[0] > 1, "{lines:?}");
}

#[test]
fn what_is_too_much_is_the_first_one_over() {
    let rules = ["\"a\",\n"; MAX_CONVENTIONS + 1].concat();
    let text = format!("goal = \"g\"\nconventions = [\n{rules}]\n{}", {
        let tasks = Plan::EXAMPLE.find("[[contract]]").unwrap();
        &Plan::EXAMPLE[tasks..]
    });
    let problems = Plan::read(&text).unwrap_err();
    assert_eq!(problems[0].line, 3 + MAX_CONVENTIONS);
    let long = Plan::read(&"#".repeat(MAX_PLAN_BYTES + 1)).unwrap_err();
    assert_eq!((long.len(), long[0].line), (1, 1));
}
