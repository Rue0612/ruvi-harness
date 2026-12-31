use std::time::{Duration, Instant};

use super::check::MAX_TEXT_CHARS;
use super::{MAX_ROADMAP_BYTES, Roadmap, State, Task};

fn found(text: &str) -> Vec<Task> {
    let all = Roadmap::from_markdown(text);
    assert_eq!(all.check(), []);
    all.tasks
}

/// Number, name, stage, and whether it is done, of each task.
fn brief(text: &str) -> Vec<(String, String, String, bool)> {
    let brief = |task: Task| {
        assert!(task.owner.is_none() && task.id.is_none());
        let done = task.state == Some(State::Done);
        let stage = task.stage.unwrap_or_default();
        (task.number.unwrap_or_default(), task.name, stage, done)
    };
    found(text).into_iter().map(brief).collect()
}

fn row(number: &str, name: &str, stage: &str, done: bool) -> (String, String, String, bool) {
    (number.to_owned(), name.to_owned(), stage.to_owned(), done)
}

#[test]
fn checkboxes_tables_and_numbered_items_are_tasks() {
    let text = "\
# Tasks

- Read the rules first.

## Done

- `T1.1`: workspace

## v1

**1.1 Code maps** ([design](./a.md))
- [x] Rust index, graph
- [ ] 2.3 Many tasks. On one screen
  - [ ] B. One team: a plan

## Beta

| Task | What | Keys |
| :--- | :--- | :--- |
| `T5.1` | Debug client: breakpoints. | `<F5>` |
";
    let expected = [
        row("T1.1", "workspace", "Done", true),
        row("", "Rust index, graph", "1.1 Code maps", true),
        row("2.3", "Many tasks", "1.1 Code maps", false),
        row("", "B. One team", "1.1 Code maps", false),
        row("T5.1", "Debug client", "Beta", false),
    ];
    assert_eq!(brief(text), expected);
}

#[test]
fn prose_and_code_are_not_tasks() {
    let text =
        "- 1.5 GB is the limit\n- plain\n\n```\n- [ ] in code\n## Not a stage\n```\n| a | b |\n";
    assert_eq!(brief(text), []);
}

#[test]
fn an_item_goes_on_until_an_empty_line() {
    let text =
        "- [ ] **A long** [name](x.md) that\n  goes on. Needs `T1.2`.\n\nNot it.\n- [ ] `T1.2` b";
    let tasks = found(text);
    assert_eq!(tasks[0].name, "A long name that goes on");
    assert_eq!(tasks[0].needs, ["T1.2"]);
}

#[test]
fn only_needs_that_are_there_are_kept() {
    let text = "\
- `T1.1` a. Needs `T1.2`, `T9.9` and T1.3. Also needs the network, needs `T1.2`.
- `T1.2` b. Needs `T1.2`.
- `T1.3` c
";
    let needs: Vec<_> = found(text).into_iter().map(|task| task.needs).collect();
    assert_eq!(needs, [vec!["T1.2", "T1.3"], vec![], vec![]]);
}

/// No item is lost, and no two tasks get the same number.
#[test]
fn several_numbers_or_one_used_twice_go_in_the_name() {
    let text =
        "- `T1.1` to `T1.5`: core, text\n- `T3.2a`, `T3.2b`: hints\n- `T4.1`: a\n- `T4.1`: b";
    let expected = [
        row("", "T1.1 to T1.5: core, text", "", false),
        row("", "T3.2a, T3.2b: hints", "", false),
        row("T4.1", "a", "", false),
        row("", "T4.1: b", "", false),
    ];
    assert_eq!(brief(text), expected);
}

#[test]
fn a_hostile_text_still_makes_tasks_that_pass() {
    let long = "é".repeat(MAX_TEXT_CHARS + 1);
    let text = format!(
        "## {long}\n- [ ] {long}\n- [ ] a\tb\u{1b}[31m\n- [ ] \n- [ ] `\n- [ ] [x](\n|\n||\n**\n-"
    );
    let tasks = found(&text);
    assert_eq!(tasks[0].name.chars().count(), MAX_TEXT_CHARS);
    assert!(tasks[0].name.ends_with('…'));
    assert_eq!(tasks[1].name, "a b [31m");
}

#[test]
fn only_new_tasks_are_added() {
    let mut plan = Roadmap::from_toml(Roadmap::EXAMPLE).unwrap();
    let before = plan.clone();
    let text = "- [x] `T8.1` Renamed\n- [ ] Sign in on two computers\n- [ ] `T8.3` New";
    assert_eq!(plan.add_new(Roadmap::from_markdown(text)), 1);
    assert_eq!(plan.tasks[..3], before.tasks);
    assert_eq!(plan.tasks[3].number.as_deref(), Some("T8.3"));
    assert_eq!(plan.add_new(Roadmap::from_markdown(text)), 0);
}

/// Each of these takes minutes when the time grows with the square.
#[test]
fn a_long_hostile_line_is_read_at_once() {
    let long = |part: &str| format!("- [ ] {}", part.repeat(MAX_ROADMAP_BYTES / part.len()));
    let needs: Vec<_> = (0..30_000).map(|n| format!("T{n}.1")).collect();
    for text in [
        long("["),
        long("[a]("),
        long("](docs/decisions/"),
        long(". "),
        long("needs "),
        format!("- [ ] a needs {}", needs.join(", ")),
    ] {
        let started = Instant::now();
        assert!(found(&text).len() <= 1);
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
