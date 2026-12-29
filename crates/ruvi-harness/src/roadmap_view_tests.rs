use ruvi_harnessd::agent_confirm::DIALOG_MESSAGE_LIMIT;

use super::*;

/// One task that is in the plan already, then a new one for each stage.
fn offer(stages: &[String]) -> Offer {
    let row = |stage: &String| json!({ "task": { "name": "a", "stage": stage }, "status": "free" });
    let mut tasks = vec![row(&"Old".to_owned())];
    tasks.extend(stages.iter().map(row));
    let offer = json!({ "text": "", "from": "", "added": stages.len(), "tasks": tasks });
    serde_json::from_value(offer).unwrap()
}

#[test]
fn the_question_counts_only_the_new_tasks() {
    let asked = question(&offer(&["Now", "Later", "Now"].map(str::to_owned)));
    assert_eq!(asked.title, "Add 3 tasks to the plan?");
    assert!(asked.message.ends_with("\n2 in Now\n1 in Later"));
    assert_eq!(asked.cancel_id.as_deref(), Some(CANCEL));
}

#[test]
fn many_long_stages_still_fit_in_the_question() {
    let stages: Vec<String> = (0..500).map(|n| format!("{n:0200}")).collect();
    let asked = question(&offer(&stages));
    assert!(asked.message.chars().count() <= DIALOG_MESSAGE_LIMIT);
    assert!(asked.message.ends_with("\n490 in other stages"));
}
