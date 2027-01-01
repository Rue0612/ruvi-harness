//! Tests of the steps in the answer about a whole walkthrough.

use super::*;

fn nodes() -> Vec<Node> {
    let ids = [SUMMARY_NODE_ID, "a", "b", "c", "d", PULL_TITLE_ID];
    let node = |id: &str| Node {
        id: id.to_owned(),
        title: id.to_owned(),
        path: None,
    };
    ids.map(node).into()
}

/// Each path with its steps, a line each.
fn told(answer: &str) -> Vec<String> {
    let paths = steps_of(answer, &nodes(), &CanaryRegistry::default());
    let lines = paths.iter().flat_map(|path| {
        let word = if path.group { "Group" } else { "When" };
        let steps = path.steps.iter().map(|step| {
            let when = step.when.as_ref().map(|when| format!(" if {when}"));
            format!(
                "{}{}: {}",
                step.nodes.join(" "),
                when.unwrap_or_default(),
                step.title
            )
        });
        std::iter::once(format!("{word} {}", path.title)).chain(steps)
    });
    lines.collect()
}

#[test]
fn steps_come_in_order_with_their_items() {
    let answer = "1: All of it.\n2: Why.\n\nWhen: You save a file\n\
        Step 3, 2: The editor checks it\nstep 4 if it changed: It asks: keep which?\n\
        Group: Tests and help\nStep 5: The tests save twice";
    assert_eq!(
        told(answer),
        [
            "When You save a file",
            "b a: The editor checks it",
            "c if it changed: It asks: keep which?",
            "Group Tests and help",
            "d: The tests save twice",
        ]
    );
    assert_eq!(split(answer).0, "1: All of it.\n2: Why.\n\n");
}

/// Each item is in one step, and none is made up: what the answer leaves out
/// or can't say well is for Ruvi to show as not explained.
#[test]
fn what_is_about_no_item_is_left_out() {
    let answer = "Step 2: before any start\nWhen: You save\nStep 1: all of it\n\
        Step 6: its title\nStep 9, 0: nothing\nStep two: no number\n\
        Step 2: It saves\nStep 2, 3: It saves again\nStep 4:  \nWhen: You leave\n\
        Group: Not explained\nStep 5: hidden\nGroup: what was CHECKED\nStep 5: passed";
    assert_eq!(
        told(answer),
        ["When You save", "a: It saves", "b: It saves again"]
    );
}

/// Ruvi refuses two paths with one title.
#[test]
fn a_title_told_twice_goes_on() {
    let answer = "When: You save\nStep 2: one\nGroup: Help\nStep 3: two\n\
        WHEN: You  save\nStep 4: three";
    assert_eq!(
        told(answer),
        [
            "When You save",
            "a: one",
            "c: three",
            "Group Help",
            "b: two"
        ]
    );
}

#[test]
fn a_title_passes_the_checks_of_any_explanation() {
    let code = "When: You save\nStep 2: run ``` this\nStep 3: It\u{1b}[31m saves\nStep 4: Fine";
    assert_eq!(told(code), ["When You save", "c: Fine"]);
    let long = format!("When: {}\nStep 2: {}", "w".repeat(200), "t".repeat(200));
    let long = steps_of(&long, &nodes(), &CanaryRegistry::default());
    assert!(long[0].title.chars().count() <= MAX_WHEN_CHARS);
    assert!(long[0].steps[0].title.chars().count() <= MAX_NODE_TITLE_CHARS);
}

/// One change needs no steps, so none are asked for.
#[test]
fn steps_are_asked_only_for_several_changes() {
    assert!(ask(&nodes()).is_some());
    assert!(ask(&nodes()[..2]).is_none());
    assert_eq!(told("1: All.\n2: Only texts."), Vec::<String>::new());
}
