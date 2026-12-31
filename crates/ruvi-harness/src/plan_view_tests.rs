//! Turning the pages, and what counts as read.

use serde_json::json;

use super::*;
use crate::plan_pages::tests::plan;
use crate::test_daemon::Ruvi;

#[tokio::test]
async fn a_page_on_the_screen_is_read_until_it_changes() {
    let (mut ruvi, chats) = (Ruvi::new(), Chats::default());
    let view = PlanView::default();
    let pages = serde_json::from_value(plan()).unwrap();
    let about = ("Inline hints".to_owned(), Some("keep"));
    let (host, answer) = (ruvi.host.clone(), json!({ "view": 7 }));
    let keys = KeysConfig::default();
    let ((), opened) = tokio::join!(
        view.show(&host, &chats, pages, about, keys),
        ruvi.take(methods::UI_OPEN, &answer)
    );
    assert_eq!(opened["title"], "Inline hints › keep  3 of 4");
    let key = |view: u64, action| json!({ "view": view, "action": action });
    assert!(!view.key(&host, &chats, &key(8, NEXT)), "another window");
    assert!(view.key(&host, &chats, &key(7, NEXT)));
    let turned = ruvi.take(methods::UI_UPDATE, &json!(null)).await;
    assert_eq!(turned["title"], "Inline hints › key  4 of 4");
    let shown: Vec<_> = turned["keys"].as_array().unwrap().iter().collect();
    assert_eq!((shown.len(), &shown[0]["action"]), (1, &json!(PREVIOUS)));

    let task =
        |id: &str, hash: &str| json!({ "id": id, "goal": "g", "state": "draft", "hash": hash });
    let goal = json!({ "id": "goal-1", "name": "n", "repoRoot": "/p", "state": "draft",
        "done": 0, "by": "c-1", "hash": "h", "pageHash": "h-plan",
        "tasks": [task("ask", "h-ask"), task("keep", "h-keep"), task("key", "other")] });
    let mut teams: Teams = serde_json::from_value(json!({ "goals": [goal] })).unwrap();
    view.mark(&mut teams);
    let read: Vec<bool> = teams.goals[0].tasks.iter().map(|task| task.read).collect();
    assert_eq!(
        read,
        [false, true, false],
        "the last one is another text now"
    );
    assert_eq!(teams.goals[0].unread(), 3, "with the page of the plan");

    view.closed(&json!({ "view": 7 }));
    assert!(!view.key(&host, &chats, &key(7, NEXT)));
}

#[tokio::test]
async fn showing_twice_reuses_existing_float_and_records_read_page() {
    let (mut ruvi, chats) = (Ruvi::new(), Chats::default());
    let view = PlanView::default();
    let pages: Plan = serde_json::from_value(plan()).unwrap();
    let (host, answer) = (ruvi.host.clone(), json!({ "view": 7 }));
    let ((), _) = tokio::join!(
        view.show(
            &host,
            &chats,
            pages,
            ("Inline hints".to_owned(), Some("ask")),
            KeysConfig::default(),
        ),
        ruvi.take(methods::UI_OPEN, &answer)
    );

    let pages: Plan = serde_json::from_value(plan()).unwrap();
    let ((), updated) = tokio::join!(
        view.show(
            &host,
            &chats,
            pages,
            ("Inline hints".to_owned(), Some("keep")),
            KeysConfig::default(),
        ),
        ruvi.take(methods::UI_UPDATE, &Value::Null)
    );
    assert_eq!(updated["view"], 7);
    assert_eq!(updated["title"], "Inline hints › keep  3 of 4");
    assert!(view.lock().read.contains("h-ask"));
    assert!(view.lock().read.contains("h-keep"));
}
