//! Writing a plan's file, against a fake Ruvi and a fake daemon.

use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::test_daemon::{Ruvi, fake_calls};

const TEXT: &str = "goal = \"g\"\n\n[[task]]\nid = \"ask\"\n\n[[task]]\nid = \"keep\"\n";

fn edit(dir: &Path) -> Edit {
    Edit {
        socket: dir.join(ruvi_harnessd::socket::DEFAULT_SOCKET_NAME).into(),
        goal: "goal-5".to_owned(),
        task: None,
        hash: "0123456789abcdef".to_owned(),
        text: TEXT.to_owned(),
    }
}

/// Opens the text on the task `keep`. Returns its file.
async fn opened(texts: &PlanTexts, ruvi: &mut Ruvi, dir: &Path) -> PathBuf {
    let (host, folder) = (ruvi.host.clone(), dir.join(PLANS_DIR));
    let answer = json!({ "buffer": 1 });
    let (done, open) = tokio::join!(
        texts.open(&host, (&folder, 30), edit(dir), Some("keep")),
        ruvi.take(methods::EDITOR_OPEN, &answer)
    );
    done.unwrap();
    assert_eq!((&open["line"], &open["target"]), (&json!(6), &json!("tab")));
    PathBuf::from(open["path"].as_str().unwrap())
}

fn written(path: &Path) -> Value {
    json!({ "event": WRITTEN, "path": path, "buffer": 1 })
}

#[tokio::test]
async fn each_write_sends_the_text_and_names_the_last_one() {
    let dir = tempfile::tempdir().unwrap();
    let calls = fake_calls(
        dir.path(),
        &[("team/change", json!({ "hash": "second", "problems": [] }))],
    );
    let (texts, mut ruvi) = (PlanTexts::default(), Ruvi::new());
    let path = opened(&texts, &mut ruvi, dir.path()).await;
    let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&path), mode(path.parent().unwrap())), (0o600, 0o700));

    let host = ruvi.host.clone();
    texts.saved(&host, &written(Path::new("/p/src/lib.rs")));
    for new in ["one", "two"] {
        std::fs::write(&path, new).unwrap();
        texts.saved(&host, &written(&path));
        let marks = ruvi
            .take(methods::EDITOR_DIAGNOSTICS_SET, &json!(null))
            .await;
        assert_eq!(marks["diagnostics"], json!([]));
        let told = ruvi.take("ui/notify", &json!(null)).await;
        assert!(told["message"].as_str().unwrap().contains("has your text"));
    }
    let calls = calls.lock().unwrap();
    let sent = calls.iter().map(|call| &call["params"]);
    let sent: Vec<_> = sent.map(|sent| [&sent["hash"], &sent["text"]]).collect();
    assert_eq!(sent, [["0123456789abcdef", "one"], ["second", "two"]]);
    drop(calls);
    texts.finish(30);
    assert!(!path.exists());
}

#[tokio::test]
async fn a_problem_is_marked_under_its_line_and_the_text_stays() {
    let dir = tempfile::tempdir().unwrap();
    let problems = json!([{ "line": 4, "message": "no such task" },
        { "line": null, "message": "another" }]);
    fake_calls(
        dir.path(),
        &[("team/change", json!({ "problems": problems }))],
    );
    let (texts, mut ruvi) = (PlanTexts::default(), Ruvi::new());
    let path = opened(&texts, &mut ruvi, dir.path()).await;
    std::fs::write(&path, "wrong").unwrap();
    texts.saved(&ruvi.host.clone(), &written(&path));
    let marks = ruvi
        .take(methods::EDITOR_DIAGNOSTICS_SET, &json!(null))
        .await;
    assert_eq!(
        marks["diagnostics"],
        json!([
            { "line": 3, "severity": "error", "message": "no such task" },
            { "line": 0, "severity": "error", "message": "another" },
        ])
    );
    let went = ruvi
        .take(methods::EDITOR_OPEN, &json!({ "buffer": 1 }))
        .await;
    assert_eq!(
        (&went["line"], &went["target"]),
        (&json!(3), &json!("current"))
    );
    let told = ruvi.take("ui/notify", &json!(null)).await;
    assert_eq!(
        told["message"],
        "the plan did not change: 2 problems, the first on line 4"
    );
    texts.finish(30);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "wrong");

    // The next Ruvi opens it again, not the draft's text over it.
    let again = opened(&PlanTexts::default(), &mut ruvi, dir.path()).await;
    assert_eq!(
        (std::fs::read_to_string(&again).unwrap(), again),
        ("wrong".to_owned(), path)
    );
}

/// The plan may be another one by now, or answered.
#[tokio::test]
async fn a_refusal_leaves_the_text() {
    let dir = tempfile::tempdir().unwrap();
    fake_calls(dir.path(), &[]);
    let (texts, mut ruvi) = (PlanTexts::default(), Ruvi::new());
    let path = opened(&texts, &mut ruvi, dir.path()).await;
    std::fs::write(&path, "mine").unwrap();
    texts.saved(&ruvi.host.clone(), &written(&path));
    ruvi.take(methods::EDITOR_DIAGNOSTICS_SET, &json!(null))
        .await;
    let told = ruvi.take("ui/notify", &json!(null)).await;
    assert!(told["message"].as_str().unwrap().contains("still here"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine");
    // Nothing of the user's stays on disk when they keep no chats.
    texts.finish(0);
    assert!(!path.exists());
}

/// Each of two stuck tasks of one plan has a text of its own: the daemon
/// takes a change only for the task that it is for.
#[tokio::test]
async fn two_tasks_of_a_plan_have_two_texts() {
    let dir = tempfile::tempdir().unwrap();
    let calls = fake_calls(
        dir.path(),
        &[(
            "team/change_task",
            json!({ "hash": "second", "problems": [] }),
        )],
    );
    let (texts, mut ruvi) = (PlanTexts::default(), Ruvi::new());
    let (host, folder) = (ruvi.host.clone(), dir.path().join(PLANS_DIR));
    let mut paths = Vec::new();
    for task in ["ask", "keep"] {
        let edit = Edit {
            task: Some(task.to_owned()),
            ..edit(dir.path())
        };
        let answer = json!({ "buffer": 1 });
        let (done, open) = tokio::join!(
            texts.open(&host, (&folder, 30), edit, Some(task)),
            ruvi.take(methods::EDITOR_OPEN, &answer)
        );
        done.unwrap();
        paths.push(PathBuf::from(open["path"].as_str().unwrap()));
    }
    std::fs::write(&paths[1], "new").unwrap();
    texts.saved(&host, &written(&paths[1]));
    ruvi.take(methods::EDITOR_DIAGNOSTICS_SET, &json!(null))
        .await;
    ruvi.take("ui/notify", &json!(null)).await;
    assert_eq!(calls.lock().unwrap()[0]["params"]["task"], "keep");
    assert_ne!(paths[0], paths[1]);
}

#[test]
fn the_line_of_a_task_is_that_of_its_id() {
    assert_eq!(line_of(TEXT, "ask"), Some(4));
    assert_eq!(line_of("id='a'", "a"), Some(1));
    assert_eq!(line_of("ident = \"a\"\n", "a"), None);
}

/// A Ruvi that can't mark lines: the message has the first problem itself.
#[test]
fn an_unmarked_problem_is_told_whole() {
    let one = [Problem {
        line: Some(4),
        message: "no such task".to_owned(),
    }];
    assert_eq!(
        told(&one, false).unwrap(),
        "the plan did not change: line 4: no such task"
    );
    assert_eq!(
        told(&one, true).unwrap(),
        "the plan did not change: 1 problem, on line 4"
    );
}

/// A text of the user that can't be read is not lost for that.
#[tokio::test]
async fn a_text_that_cannot_be_read_is_not_written_over() {
    let dir = tempfile::tempdir().unwrap();
    let mut ruvi = Ruvi::new();
    let path = opened(&PlanTexts::default(), &mut ruvi, dir.path()).await;
    for theirs in [vec![b'#'; MAX_TEXT_BYTES + 1], vec![0xff]] {
        std::fs::write(&path, &theirs).unwrap();
        opened(&PlanTexts::default(), &mut ruvi, dir.path()).await;
        assert!(std::fs::read(&path).unwrap() == theirs);
    }
}
