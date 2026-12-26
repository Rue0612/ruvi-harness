use super::{brief, try_again};
use crate::plan::Plan;
use crate::team::Failure;

const EXAMPLE: &str = include_str!("../plan/example.toml");

fn plan() -> Plan {
    Plan::from_toml(EXAMPLE).unwrap()
}

#[test]
fn an_agent_is_told_its_own_task_and_what_it_shares() {
    let text = brief(&plan(), "show-tokens").unwrap();
    for part in [
        "The list of saved chats shows",
        "Show the tokens on each line",
        "crates/ruvi-harness/src/chats_view.rs",
        "A chat saved before this change shows nothing",
        "pub struct ChatTokens { pub input: u64, pub output: u64 }",
        "each_line_shows_the_tokens_of_its_chat",
        "crates/ruvi-harness/src/chats_view_tokens_tests.rs",
    ] {
        assert!(text.contains(part), "missing: {part}\n{text}");
    }
}

#[test]
fn an_agent_is_not_told_the_code_of_any_test() {
    let plan = plan();
    for task in &plan.tasks {
        let text = brief(&plan, &task.id).unwrap();
        for line in plan.tasks.iter().flat_map(|t| t.test.code.lines()) {
            let line = line.trim();
            let telling = line.len() > 10 && !line.contains(&task.test.name);
            assert!(!telling || !text.contains(line), "told: {line}");
        }
    }
}

#[test]
fn an_unknown_task_has_no_brief() {
    assert_eq!(brief(&plan(), "other"), None);
}

#[test]
fn a_failure_is_told_with_the_name_of_the_test() {
    let failure = Failure {
        message: "left: 1, right: 2".to_owned(),
        at: Some("src/a.rs:3:4".to_owned()),
    };
    let plan = plan();
    let text = try_again(&plan.tasks[0], &failure);
    for part in ["a_chat_adds_up", "left: 1, right: 2", "src/a.rs:3:4"] {
        assert!(text.contains(part), "missing: {part}\n{text}");
    }
}
