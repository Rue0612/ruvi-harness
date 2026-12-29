use ruvi_harnessd::agent_confirm::DIALOG_MESSAGE_LIMIT;

use super::*;
use crate::test_daemon::{Daemon, Ruvi};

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

/// Against a real daemon: the copy adds nothing without the user's yes.
#[tokio::test]
async fn the_tasks_are_added_only_with_a_yes() {
    let (daemon, mut ruvi) = (Daemon::new(), Ruvi::new());
    let list = "## Now\n- [ ] `T8.1` Review to PR\n- [x] `T7.9` Files as tabs";
    std::fs::write(daemon.root().join(TASKS_FILE), list).unwrap();
    let source = Source {
        root: daemon.root(),
        socket: daemon.socket().into(),
    };
    let view = RoadmapView::default();
    let opening = tokio::spawn({
        let (view, host, source) = (view.clone(), ruvi.host.clone(), source.clone());
        async move { view.open(&host, source).await }
    });
    let (method, opened) = ruvi.next(&json!({ "flow": 4 })).await;
    assert_eq!(
        (&*method, &opened["layout"]),
        (methods::UI_FLOW_OPEN, &json!("around"))
    );
    opening.await.unwrap().unwrap();

    let copy = json!({ "flow": 4, "node": "plan", "action": IMPORT });
    assert!(!view.action(&ruvi.host, &json!({ "flow": 5, "action": IMPORT })));
    assert!(view.action(&ruvi.host, &copy));
    let (method, asked) = ruvi.next(&json!({ "choice": CANCEL })).await;
    assert_eq!(method, methods::UI_CONFIRM);
    assert_eq!(asked["title"], "Add 2 tasks to the plan?");
    assert_eq!(source.read().await.unwrap(), []);

    view.action(&ruvi.host, &copy);
    ruvi.next(&json!({ "choice": ADD })).await;
    let (method, shown) = ruvi.next(&Value::Null).await;
    assert_eq!(
        (&*method, &shown["flow"]),
        (methods::UI_FLOW_UPDATE, &json!(4))
    );
    let (_, told) = ruvi.next(&Value::Null).await;
    assert_eq!(told["message"], "2 tasks added to the plan");
    assert_eq!(source.read().await.unwrap().len(), 2);

    view.closed(&json!({ "flow": 4 }));
    assert!(!view.action(&ruvi.host, &copy));
}
