use super::*;

pub fn access() -> Access {
    Access {
        id: "claude-1".to_owned(),
        repo_root: "/p".into(),
        request: "request-1".to_owned(),
        why: "make the icons".to_owned(),
        task: None,
    }
}

fn text(screen: &Screen) -> String {
    let line = |line: &Vec<Span>| line.iter().map(|s| s.text.as_str()).collect::<String>();
    screen.lines.iter().map(line).collect::<Vec<_>>().join("\n")
}

fn allow_page(differs: &[&str]) -> Screen {
    let checked = Checked {
        command: "./gen.sh --all".to_owned(),
        seen: "abc".to_owned(),
        differs: differs.iter().map(|path| (*path).to_owned()).collect(),
    };
    screen(&access(), &Page::Allow(checked))
}

#[test]
fn the_words_of_the_agent_are_a_quote_over_the_field() {
    let page = Page::Write {
        problem: None,
        wrote: None,
    };
    let screen = screen(&access(), &page);
    assert_eq!(screen.title, "claude-1 asks for access");
    let at = screen.field.unwrap();
    let above = &screen.lines[..at];
    assert_eq!(above[1][0].text, ITS_WORDS);
    assert_eq!(above[2][0].text, "“make the icons”");
    // The only choice allows nothing.
    let choices: Vec<_> = screen.rows.iter().filter(|r| **r != Row::Text).collect();
    assert_eq!(choices, [&Row::Deny]);
}

#[test]
fn the_exact_command_is_shown_before_it_is_allowed() {
    let screen = allow_page(&[]);
    assert!(text(&screen).contains("\n./gen.sh --all\n"));
    assert!(!text(&screen).contains("icons"), "nothing of the agent");
    assert_eq!(screen.rows[screen.cursor.unwrap()], Row::Once);
}

/// The agent may have written the file that the command runs.
#[test]
fn a_file_that_is_not_the_users_is_named_and_allows_nothing_by_accident() {
    let screen = allow_page(&["gen.sh"]);
    assert!(text(&screen).contains("gen.sh is not the same in your project"));
    assert_eq!(screen.rows[screen.cursor.unwrap()], Row::Change);
}

#[test]
fn a_command_that_cant_be_allowed_says_why() {
    let page = Page::Write {
        problem: Some("no shell".to_owned()),
        wrote: Some("a | b".to_owned()),
    };
    let text = text(&screen(&access(), &page));
    assert!(
        text.contains("Not allowed: no shell\nYou wrote: a | b"),
        "{text}"
    );
}
