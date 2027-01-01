//! Which of two answers about a chat's pull request counts.

use super::*;

fn target() -> Target {
    Target {
        socket: std::path::PathBuf::from("/nowhere.sock").into(),
        project_root: "/project".into(),
        id: "a-1".to_owned(),
    }
}

fn code(commit: &str) -> SentCode {
    SentCode {
        solving: Vec::new(),
        branch: "ruvi/louder".to_owned(),
        commit: commit.to_owned(),
        ticket: "t-1".to_owned(),
        files: vec![AcceptedFile {
            path: "a.rs".to_owned(),
            before: None,
            after: Some("a\n".to_owned()),
        }],
    }
}

/// A review ended in the pull request, and this Ruvi knows of `commit`.
fn add(sent: &Sent, commit: &str) {
    let mut all = lock(&sent.0);
    let kept = all.entry(agent_of(&target())).or_default();
    (kept.code, kept.unsaved) = (Some(code(commit)), true);
    kept.added += 1;
}

/// The daemon knows what the user's files have, and whether the chat is still
/// the same one: an agent's id can be used again.
#[test]
fn what_the_daemon_says_counts() {
    let sent = Sent::default();
    sent.prepared(&target(), 0, Some(code("c-1")));
    assert_eq!(sent.of(&target()), Some(code("c-1")));
    sent.prepared(&target(), 0, None);
    assert_eq!(sent.of(&target()), None);
    sent.prepared(
        &target(),
        0,
        Some(SentCode {
            solving: Vec::new(),
            files: Vec::new(),
            ..code("c-1")
        }),
    );
    assert_eq!(sent.of(&target()), None, "all of it is in the files");
}

/// A file that starts from the user's newest code still goes to the pull
/// request, also when nothing else is there.
#[test]
fn a_pull_request_that_is_being_solved_is_still_the_chats() {
    let sent = Sent::default();
    let solving = SentCode {
        files: Vec::new(),
        solving: vec!["a.rs".to_owned()],
        ..code("c-1")
    };
    sent.prepared(&target(), 0, Some(solving.clone()));
    assert_eq!(sent.of(&target()), Some(solving));
}

/// A review that ended while the daemon prepared the next one is not lost.
#[test]
fn an_answer_from_before_the_last_review_ended_does_not_count() {
    let sent = Sent::default();
    let asked = sent.added(&target());
    add(&sent, "c-1");
    sent.saved(&target(), &code("c-1"));
    sent.prepared(&target(), asked, None);
    assert_eq!(sent.of(&target()), Some(code("c-1")));

    let asked = sent.added(&target());
    sent.prepared(&target(), asked, None);
    assert_eq!(sent.of(&target()), None);
    add(&sent, "c-2");
    let asked = sent.added(&target());
    sent.prepared(&target(), asked, Some(code("c-1")));
    assert_eq!(sent.of(&target()), Some(code("c-2")), "not saved yet");
}
