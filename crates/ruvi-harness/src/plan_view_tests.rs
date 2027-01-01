//! Turning the pages, and what counts as read.

use serde_json::json;

use super::*;
use crate::plan_pages::tests::plan;
use crate::test_daemon::Ruvi;

#[tokio::test]
async fn a_page_is_read_once_ruvi_says_so_until_it_changes() {
    let (mut ruvi, chats) = (Ruvi::new(), Chats::default());
    let view = PlanView::default();
    let pages = serde_json::from_value(plan()).unwrap();
    let about = ("Inline hints".to_owned(), Some("keep"));
    let (host, answer) = (ruvi.host.clone(), json!({ "view": 7 }));
    let keys = KeysConfig::default();
    let ((), opened) = tokio::join!(
        view.show(&host, pages, about, keys),
        ruvi.take(methods::UI_OPEN, &answer)
    );
    assert_eq!(opened["title"], "Inline hints › keep  3 of 4");
    assert_eq!(opened["page"], "h-keep");
    assert!(!view.is_read("h-keep"), "opened is not read");
    let key = |view: u64, action| json!({ "view": view, "action": action });
    assert!(!view.key(&host, &chats, &key(8, NEXT)), "another window");
    let with = |action, read| json!({ "view": 7, "action": action, "read": read });
    assert!(view.key(&host, &chats, &with(NEXT, "h-keep")));
    let turned = ruvi.take(methods::UI_UPDATE, &json!(null)).await;
    assert_eq!(turned["title"], "Inline hints › key  4 of 4");
    assert_eq!(turned["page"], "h-key");
    assert!(view.key(&host, &chats, &with("other", "of no page")));
    assert!(!view.is_read("of no page"));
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
    assert_eq!(read, [false, true, false], "only the page that was read");
    assert_eq!(teams.goals[0].unread(), 3, "with the page of the plan");

    view.closed(&chats, &json!({ "view": 8, "read": "h-key" }));
    assert!(!view.is_read("h-key"), "another window");
    let news = chats.news().listen();
    view.closed(&chats, &json!({ "view": 7, "read": "h-key" }));
    assert!(view.is_read("h-key"), "closing says it too");
    assert!(news.has_changed().unwrap(), "the map counts again");
    assert!(!view.key(&host, &chats, &key(7, NEXT)));
}

#[tokio::test]
async fn a_second_plan_closes_the_window_of_the_first() {
    let (mut ruvi, chats) = (Ruvi::new(), Chats::default());
    let view = PlanView::default();
    let host = ruvi.host.clone();
    let show = |task| {
        let pages = serde_json::from_value(plan()).unwrap();
        let about = ("Inline hints".to_owned(), Some(task));
        view.show(&host, pages, about, KeysConfig::default())
    };
    let first = json!({ "view": 7 });
    tokio::join!(show("ask"), ruvi.take(methods::UI_OPEN, &first));
    let closed = tokio::select! {
        () = show("keep") => panic!("the first window stays open"),
        closed = async {
            ruvi.take(methods::UI_OPEN, &json!({ "view": 8 })).await;
            ruvi.take(methods::UI_CLOSE, &Value::Null).await
        } => closed,
    };
    assert_eq!(closed, first);
    let key = |view: u64| json!({ "view": view, "action": NEXT });
    assert!(!view.key(&host, &chats, &key(7)));
    assert!(view.key(&host, &chats, &key(8)));
}
