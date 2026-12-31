use super::*;
use crate::roadmap_import::Source;
use crate::test_daemon::{Daemon, Ruvi};

fn work(name: Option<&str>, task: Option<&str>) -> Work {
    Work {
        root: "/p".into(),
        worker: Worker::Agent("c-1".to_owned()),
        name: name.map(str::to_owned),
        team: None,
        task: task.map(str::to_owned),
    }
}

fn free(id: &str, number: Option<&str>) -> FreeTask {
    FreeTask {
        id: id.to_owned(),
        number: number.map(str::to_owned),
        name: format!("Do {id}"),
        status: Status::Free,
    }
}

fn texts(rows: &[Row]) -> Vec<String> {
    let text = |row: &Row| row.line.iter().map(|span| span.text.as_str()).collect();
    rows.iter().map(text).collect()
}

#[test]
fn new_work_is_a_new_task_or_one_that_nobody_does() {
    let rows = rows(&work(Some("Fix it"), None), &[free("a", Some("T1"))]);
    assert_eq!(texts(&rows), ["New task  Fix it", "T1  Do a  can start"]);
    assert_eq!(rows[0].choice, Choice::New("Fix it".to_owned()));
    assert_eq!(rows[1].choice, Choice::Task("a".to_owned()));
}

#[test]
fn work_in_the_plan_can_leave_it_and_is_never_added_twice() {
    let rows = rows(&work(Some("Fix it"), Some("b")), &[free("a", None)]);
    assert_eq!(
        texts(&rows),
        ["No task  this work is new again", "Do a  can start"]
    );
    assert_eq!(rows[0].choice, Choice::NoTask);
}

#[test]
fn work_without_a_name_only_takes_a_task_of_the_plan() {
    assert_eq!(texts(&rows(&work(None, None), &[free("a", None)])).len(), 1);
}

/// Against a real daemon: nothing is in the plan before the user picks it.
#[tokio::test]
async fn picking_a_line_changes_the_plan() {
    let (daemon, mut ruvi) = (Daemon::new(), Ruvi::new());
    daemon.chat("c-1", "Fix it", 0);
    let mut its = work(Some("Fix it"), None);
    its.root = daemon.root();
    let source = Source {
        root: daemon.root(),
        socket: daemon.socket().into(),
    };
    let view = KeepView::default();
    let (shown, host, one) = (view.clone(), ruvi.host.clone(), its.clone());
    let showing = tokio::spawn(async move { shown.show(&host, one, Vec::new()).await });
    let opened = ruvi.take(methods::UI_OPEN, &json!({ "view": 8 })).await;
    showing.await.unwrap();
    assert_eq!(opened["title"], "Keep in the plan");
    assert_eq!(source.read().await.unwrap(), []);

    let host = ruvi.host.clone();
    let key = |view: u64| json!({ "view": view, "action": PICK, "line": 0 });
    assert_eq!(
        view.key(&host, &key(9)),
        None,
        "the key is of another window"
    );
    let picked = view.key(&host, &key(8)).unwrap();
    assert_eq!(view.key(&host, &key(8)), None, "it closed");
    picked.save(&source.socket).await.unwrap();
    let rows = source.read().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].task.name, "Fix it");

    let choice = Choice::NoTask;
    Picked { work: its, choice }
        .save(&source.socket)
        .await
        .unwrap();
    assert_eq!(source.read().await.unwrap().len(), 1, "the task stays");
}

#[tokio::test]
async fn without_anything_to_pick_no_window_opens() {
    let mut ruvi = Ruvi::new();
    let (view, host) = (KeepView::default(), ruvi.host.clone());
    let showing = tokio::spawn(async move { view.show(&host, work(None, None), Vec::new()).await });
    let (method, _) = ruvi.next(&Value::Null).await;
    assert_ne!(method, methods::UI_OPEN);
    showing.await.unwrap();
}
