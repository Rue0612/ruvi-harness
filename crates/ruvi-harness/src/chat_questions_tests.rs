use std::sync::mpsc::channel;

use serde_json::json;

use super::*;

fn agent() -> Agent {
    ("/p".into(), "a-1".to_owned())
}

fn ask(tool: &str) -> Value {
    json!({ "id": "a-1", "tool": tool, "summary": "ls", "input": "{}", "reason": "Look." })
}

#[test]
fn a_question_takes_one_answer_while_it_waits() {
    let questions = Questions::default();
    let (tx, answers) = channel();
    let first = questions.call(agent(), &ask("Bash"), Instant::now(), tx.clone());
    let second = questions.call(agent(), &ask("Bash"), Instant::now(), tx);
    let numbers: Vec<u64> = questions.list().iter().map(|one| one.number).collect();
    let About::Call { ask, .. } = &questions.list()[0].about else {
        panic!("it is a call");
    };
    assert_eq!((&*ask.tool, &*ask.reason), ("Bash", "Look."));

    questions.answer(numbers[0], true).unwrap();
    assert!(matches!(answers.try_recv(), Ok(Heard::Elsewhere(true))));
    questions.answer(numbers[0], true).unwrap_err();
    assert!(answers.try_recv().is_err(), "the other one got nothing");
    assert_eq!(questions.list().len(), 1);

    drop(first);
    drop(second);
    questions.answer(numbers[1], true).unwrap_err();
    assert_eq!(questions.list(), []);
    assert!(answers.try_recv().is_err());
}

/// The window would hide a part of what it gets.
#[test]
fn a_tool_with_a_name_of_the_harness_is_answered_in_the_chat() {
    use ruvi_harnessd::agent_team_forms::TOOL_TEAM_FORM;
    use ruvi_harnessd::allowed::request_tool::TOOL_REQUEST_ACCESS;

    for tool in [TOOL_TEAM_FORM, TOOL_REQUEST_ACCESS] {
        let questions = Questions::default();
        let (tx, answers) = channel();
        let _listed = questions.call(agent(), &ask(tool), Instant::now(), tx);
        let one = questions.list().remove(0);
        assert!(matches!(one.about, About::InChat(_)), "{tool}");
        questions.answer(one.number, true).unwrap_err();
        assert!(answers.try_recv().is_err());
    }
}
