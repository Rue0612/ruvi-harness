use serde_json::{Value, json};

use super::*;

fn plan(changes: &Value) -> AiPlan {
    let mut plan = json!({ "agent": "claude", "name": "Claude", "renews": "at 15:24",
        "renewed": false, "reason": "You've hit\u{1b} your limit", "extraUsage": false,
        "answer": null, "goals": [] });
    for (key, value) in changes.as_object().unwrap() {
        plan[key] = value.clone();
    }
    serde_json::from_value(plan).unwrap()
}

fn ids(plan: &AiPlan) -> Vec<String> {
    let choices = plan.choices(true).into_iter();
    choices.map(|choice| choice.id).collect()
}

#[test]
fn paying_is_offered_only_when_the_account_can() {
    let free = plan(&json!({}));
    assert_eq!(ids(&free), [WAIT, ANOTHER, STOP]);
    assert_eq!(free.choices(false)[0].label, "Wait, and go on at 15:24");
    let paid = plan(&json!({ "extraUsage": true }));
    assert_eq!(ids(&paid), [WAIT, EXTRA, ANOTHER, STOP]);
}

#[test]
fn while_agents_wait_the_user_can_still_change_it() {
    let free = plan(&json!({ "answer": "wait" }));
    assert_eq!(ids(&free), [NOW, ANOTHER, STOP]);
    let paid = plan(&json!({ "answer": "wait", "extraUsage": true }));
    assert_eq!(
        ids(&paid),
        [EXTRA, ANOTHER, STOP],
        "going on now costs money"
    );
}

#[test]
fn an_unknown_or_past_renewal_is_not_offered() {
    let unknown = plan(&json!({ "renews": null }));
    assert_eq!(ids(&unknown), [NOW, ANOTHER, STOP]);
    assert!(unknown.when().ends_with("You've hit your limit"));
    assert_eq!(unknown.title(), "Claude has no usage left");
    let past = plan(&json!({ "renewed": true }));
    assert_eq!(ids(&past), [NOW, ANOTHER, STOP]);
    assert_eq!(past.when(), "It should have renewed by now.");
}

#[test]
fn each_choice_is_one_the_daemon_knows() {
    for answer in [Answer::Wait, Answer::Now, Answer::Extra, Answer::Stop] {
        let id = json!(answer);
        assert_eq!(answer_of(id.as_str().unwrap()), Some(answer));
    }
    assert_eq!(answer_of(ANOTHER), None);
}
