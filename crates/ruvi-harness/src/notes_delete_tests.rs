//! What a yes deletes.

use ruvi_harnessd::agent_memory_answer::NoteText;

use super::*;

fn note(id: &str, from: Option<(&str, &str)>) -> KeptNote {
    KeptNote {
        note: NoteText {
            id: id.to_owned(),
            title: format!("Title of {id}"),
            text: "Text.".to_owned(),
            at: Vec::new(),
        },
        agent: from.map(|(agent, _)| agent.to_owned()),
        chat: from.map(|(_, chat)| chat.to_owned()),
        at_ms: 0,
        quarantined: false,
        goes_in: None,
    }
}

/// Two chats of agents that had the same name, and one of the harness.
fn all() -> Vec<KeptNote> {
    vec![
        note("n1", Some(("claude-1", "t-1"))),
        note("n2", None),
        note("n3", Some(("claude-1", "t-2"))),
        note("n4", Some(("claude-1", "t-1"))),
    ]
}

fn deletes(question: &Question) -> Vec<(&str, &[String])> {
    let choices = question.choices.iter();
    choices
        .map(|choice| (choice.label.as_str(), choice.notes.as_slice()))
        .collect()
}

#[test]
fn the_notes_of_the_projects_chat_are_not_of_an_agent() {
    let all = [note("n1", Some((PROJECT_CHAT, "t-1")))];
    let question = Question::several(&all[0], &all).unwrap();
    let start = "From the project's chat:\n- Title of n1";
    assert!(question.message.starts_with(start), "{}", question.message);
}

#[test]
fn an_agent_with_the_same_name_in_another_chat_is_another() {
    let all = all();
    let question = Question::several(&all[0], &all).unwrap();
    let chat = ["n1", "n4"].map(str::to_owned);
    let agents = ["n1", "n3", "n4"].map(str::to_owned);
    assert_eq!(
        deletes(&question),
        [
            ("Delete 2 notes of this chat", &chat[..]),
            ("Delete 3 notes of all agents", &agents[..]),
        ]
    );
    assert!(question.message.contains("- Title of n4"));
    assert!(!question.message.contains("n3"), "{}", question.message);
    let dialog = question.dialog();
    assert_eq!(dialog.default_id.as_deref(), Some(KEEP));
    assert_eq!(dialog.cancel_id.as_deref(), Some(KEEP));
    let yes = &dialog.choices[1..];
    assert!(yes.iter().all(|choice| choice.shortcut.is_none()));
}

#[test]
fn a_note_of_the_harness_offers_only_those_of_the_agents() {
    let all = all();
    let question = Question::several(&all[1], &all).unwrap();
    assert_eq!(deletes(&question).len(), 1);
    assert!(Question::several(&all[1], &all[1..2]).is_none());
}

#[test]
fn many_titles_do_not_hide_what_a_yes_does() {
    let mut all: Vec<KeptNote> = (0..200)
        .map(|n| note(&format!("n{n}"), Some(("claude-1", "t-1"))))
        .collect();
    all[0].note.title = "x".repeat(DIALOG_MESSAGE_LIMIT);
    let question = Question::several(&all[0], &all).unwrap();
    assert!(question.message.chars().count() <= DIALOG_MESSAGE_LIMIT);
    assert!(question.message.ends_with(AFTER_ALL));
    assert_eq!(question.choices.len(), 1, "both would delete the same");
}
