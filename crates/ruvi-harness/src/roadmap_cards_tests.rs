use super::*;

/// `(number, status, needs)` of each task.
fn plan(all: &[(&str, &str, &[&str])]) -> Plan {
    let row = |(number, status, needs): &(&str, &str, &[&str])| {
        json!({ "task": { "id": format!("id-{number}"), "number": number,
            "name": format!("Do {number}"), "needs": needs }, "status": status })
    };
    let all: Vec<Value> = all.iter().map(row).collect();
    Plan::new(serde_json::from_value(json!(all)).unwrap())
}

fn lines(card: &Card) -> Vec<String> {
    let text = |line: &Vec<Value>| line.iter().filter_map(|run| run["text"].as_str()).collect();
    card.lines.iter().map(text).collect()
}

#[test]
fn a_card_says_what_its_task_needs_and_what_waits_for_it() {
    let plan = plan(&[
        ("T1", "doing", &[]),
        ("T2", "waits", &["T1", "T3", "T4"]),
        ("T3", "review", &[]),
        ("T4", "done", &[]),
    ]);
    assert_eq!(lines(&plan.card(0)), ["nobody", "Then: T2"]);
    assert_eq!(lines(&plan.card(1)), ["nobody", "Needs: T1, T3"]);
    assert_eq!(lines(&plan.card(3)), ["nobody"]);
    let waits: Vec<_> = (0..4).map(|at| plan.card(at).waits).collect();
    assert_eq!(waits, [false, false, true, false], "only the one to answer");
    assert_eq!(plan.text(1), "T2 Do T2 · needs T1, T3, T4");
    assert_eq!(plan.text(0), "T1 Do T1");
}

#[test]
fn a_task_is_found_by_its_number_and_by_its_id() {
    let plan = plan(&[("T1", "free", &[]), ("T2", "free", &["id-T1"])]);
    assert_eq!((plan.place("T2"), plan.place("id-T2")), (Some(1), Some(1)));
    assert_eq!(plan.place("T3"), None);
    assert_eq!(plan.needs(1).collect::<Vec<_>>(), [0]);
}

#[test]
fn a_task_is_in_its_column_and_done_ones_leave_the_timeline() {
    let styles: Vec<_> = Status::ALL.iter().map(|status| status.style()).collect();
    assert_eq!(styles, [MUTED, ACCENT, INFO, WARN, OK]);
    let stages: Vec<_> = Status::ALL.iter().map(|status| status.stage()).collect();
    let (now, after) = (Some(NOW), Some(AFTER));
    assert_eq!(stages, [after, after, now, now, None]);
}
