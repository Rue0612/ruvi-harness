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

/// Against a real daemon.
#[tokio::test]
async fn the_decisions_of_the_project_are_listed() {
    let daemon = Daemon::new();
    let source = Source {
        root: daemon.root(),
        socket: daemon.socket().into(),
    };
    assert_eq!(source.decisions().await.unwrap().all(), 0);
    let dir = daemon.root().join("docs/decisions");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("0107-a-plan.md"), "# 0107. The plan\n").unwrap();
    let read = source.decisions().await.unwrap();
    assert_eq!(read.decisions[0].number, "0107");
    assert_eq!(read.decisions[0].path, "docs/decisions/0107-a-plan.md");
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
    let host = ruvi.host.clone();
    let copy = |choice: &str| {
        let (host, source) = (host.clone(), source.clone());
        let answer = json!({ "choice": choice });
        (
            tokio::spawn(async move { source.import(&host).await }),
            answer,
        )
    };
    let (copying, no) = copy(CANCEL);
    let (method, asked) = ruvi.next(&no).await;
    assert_eq!(method, methods::UI_CONFIRM);
    assert_eq!(asked["title"], "Add 2 tasks to the plan?");
    assert_eq!(copying.await.unwrap(), Ok(None));
    assert_eq!(source.read().await.unwrap(), []);

    let (copying, yes) = copy(ADD);
    ruvi.next(&yes).await;
    let told = copying.await.unwrap().unwrap();
    assert_eq!(told.as_deref(), Some("2 tasks added to the plan"));
    assert_eq!(source.read().await.unwrap().len(), 2);
}
